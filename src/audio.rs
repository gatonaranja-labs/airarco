use crate::platform::AudioServer;
use crate::{
    config::{self, RAOP, Setup, run},
    sonos,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    thread::sleep,
    time::Duration,
};

pub use crate::device::Device;
#[derive(Clone, Default, Serialize, PartialEq, Debug)]
pub struct Status {
    pub devices: Vec<Device>,
    pub default: String,
    pub setup: Setup,
    pub mixed: bool,
    pub managed: bool,
}
impl Status {
    pub fn air(&self) -> Vec<&Device> {
        self.devices.iter().filter(|d| d.air).collect()
    }
    pub fn active(&self) -> Vec<&Device> {
        self.devices.iter().filter(|d| d.active).collect()
    }
    pub fn title(&self) -> String {
        let names = self
            .active()
            .iter()
            .map(|d| d.title.as_str())
            .collect::<Vec<_>>();
        if names.is_empty() {
            "Sin salida seleccionada".to_string()
        } else {
            names.join(" + ")
        }
    }
}
#[derive(Clone, Debug)]
pub enum Action {
    Refresh,
    Reconcile,
    Setup,
    Route(Vec<String>, bool),
    Release,
    Volume(String, u8),
    Mute(String, bool),
    Startup(bool),
}
fn pulse(what: &str) -> Result<Vec<Value>> {
    let data = run("pactl", &["-f", "json", "list", what])?;
    Ok(serde_json::from_str::<Option<Vec<Value>>>(&data)?.unwrap_or_default())
}
fn strv(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
const PREFIX: &str = "airarco_mix_";
fn describe(s: &Value, info: &Value) -> Option<Device> {
    let name = s["name"].as_str()?;
    let p = &s["properties"];
    let air = name.starts_with("raop_sink.")
        || name.starts_with("raop_output.")
        || p["sess.media"] == "raop"
        || p["device.api"] == "raop"
        || p["raop.ip"].is_string()
        || strv(&s["driver"]).starts_with("module-raop-sink");
    if name.starts_with(CAST_PREFIX)
        || name.starts_with(PREFIX)
        || (!air
            && (matches!(name, "auto_null" | "dummy_output")
                || p["node.virtual"] == "true"
                || p["node.virtual"] == true
                || s["ports"].as_array().is_some_and(|ports| {
                    ports.iter().any(|port| {
                        port["name"] == s["active_port"] && port["availability"] == "not available"
                    })
                })))
    {
        return None;
    }
    let volume = s["volume"]
        .as_object()?
        .values()
        .filter_map(|v| v["value"].as_u64())
        .max()
        .unwrap_or_default();
    let mut d = Device {
        id: name.into(),
        title: s["description"].as_str().unwrap_or(name).into(),
        air,
        running: s["state"] == "RUNNING",
        volume: ((volume * 100 + 32768) / 65536).min(100) as u8,
        muted: s["mute"] == true,
        server_volume: s["flags"]
            .as_array()
            .is_some_and(|flags| flags.iter().any(|flag| flag == "HW_VOLUME_CTRL")),
        ..Default::default()
    };
    if air {
        d.ip = strv(&info["raop.ip"])
            .parse()
            .ok()
            .or_else(|| strv(&p["raop.ip"]).parse().ok());
        d.model = info["device.model"]
            .as_str()
            .or_else(|| p["device.model"].as_str())
            .or_else(|| p["device.product.name"].as_str())
            .unwrap_or_default()
            .into();
        if d.ip.is_none() {
            d.ip = strv(&p["device.string"])
                .split(['[', ']', ':'])
                .find_map(|part| part.parse().ok());
        }
        let host = info["raop.hostname"]
            .as_str()
            .unwrap_or_else(|| strv(&p["raop.hostname"]))
            .trim_end_matches('.')
            .to_ascii_uppercase();
        if let Some(mac) = host
            .strip_prefix("SONOS-")
            .and_then(|s| s.strip_suffix(".LOCAL"))
            && mac.len() == 12
            && mac.bytes().all(|b| b.is_ascii_hexdigit())
        {
            d.mac = mac.into();
            d.model = format!("Sonos {}", d.model);
        }
    }
    Some(d)
}
fn inventory() -> Result<(Vec<Device>, bool, AudioServer)> {
    let server = AudioServer::detect();
    let sinks = pulse("sinks")?;
    // pactl is the common source of truth. Metadata enrichment is optional.
    let nodes: Vec<Value> = if server == AudioServer::PipeWire {
        run("pw-dump", &[])
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut enabled = false;
    let mut info = HashMap::new();
    for n in nodes
        .iter()
        .filter(|n| n["type"] == "PipeWire:Interface:Module")
    {
        let m = &n["info"];
        if m["name"] == RAOP {
            enabled = true;
        }
        if m["name"] == "libpipewire-module-raop-sink"
            && let Ok(a) = serde_json::from_str::<Value>(strv(&m["args"]))
        {
            let key = format!(
                "raop_sink.{}.{}.{}",
                strv(&a["raop.hostname"]),
                strv(&a["raop.ip"]),
                a["raop.port"]
            );
            info.insert(key, a);
        }
    }
    let mut devices = sinks
        .iter()
        .filter_map(|s| describe(s, info.get(strv(&s["name"])).unwrap_or(&Value::Null)))
        .collect::<Vec<_>>();
    devices.sort_by_key(|d| (!d.air, d.title.to_lowercase(), d.id.clone()));
    if !enabled {
        enabled = run("pactl", &["list", "short", "modules"])?
            .lines()
            .any(|l| l.split('\t').nth(1) == Some("module-raop-discover"));
    }
    Ok((devices, enabled, server))
}
fn mix_name(ids: &[String]) -> String {
    let mut sorted = ids.to_vec();
    sorted.sort();
    let mut hash = DefaultHasher::new();
    sorted.hash(&mut hash);
    format!("{PREFIX}{:016x}", hash.finish())
}
fn mixes() -> Result<HashMap<String, (String, Vec<String>)>> {
    let mut result = HashMap::new();
    for line in run("pactl", &["list", "short", "modules"])?.lines() {
        let fields = line.split('\t').collect::<Vec<_>>();
        if let [mid, "module-combine-sink", args, ..] = fields.as_slice() {
            let params = args
                .split_whitespace()
                .filter_map(|s| s.split_once('='))
                .collect::<HashMap<_, _>>();
            if let (Some(name), Some(sinks)) = (
                params.get("sink_name"),
                params.get("sinks").or_else(|| params.get("slaves")),
            ) {
                let names = sinks.split(',').map(String::from).collect::<Vec<_>>();
                if **name == mix_name(&names) {
                    result.insert(name.to_string(), (mid.to_string(), names));
                }
            }
        }
    }
    Ok(result)
}
fn default_sink() -> String {
    run("pactl", &["get-default-sink"]).unwrap_or_default()
}

pub fn status(diagnostics: bool) -> Result<Status> {
    let (mut devices, loaded, server) = inventory()?;
    let default = default_sink();
    let all = mixes()?;
    let mix = all.get(&default);
    let mut setup = config::check(loaded || devices.iter().any(|d| d.air), server);
    if diagnostics {
        setup.firewall = config::firewall(&devices);
    }
    sonos::enrich(&mut devices);
    let members = devices
        .iter()
        .filter(|d| d.id == default || mix.is_some_and(|(_, ids)| ids.contains(&d.id)))
        .filter_map(|d| d.room.as_ref())
        .flat_map(|r| r.members.iter().cloned())
        .collect::<Vec<_>>();
    for d in &mut devices {
        d.active = d.id == default
            || mix.is_some_and(|(_, ids)| ids.contains(&d.id))
            || d.room.as_ref().is_some_and(|r| members.contains(&r.id));
    }
    Ok(Status {
        devices,
        default,
        setup,
        mixed: mix.is_some(),
        managed: sonos::managed(),
    })
}
fn normal_stream(s: &Value) -> bool {
    let p = &s["properties"];
    !strv(&s["driver"]).starts_with("module-combine-sink")
        && p["node.virtual"] != "true"
        && p["node.virtual"] != true
        && p["node.passive"] != "true"
        && p["node.passive"] != true
        && p["pulse.module.id"].is_null()
        && p["node.link-group"].is_null()
        && !matches!(
            strv(&p["media.role"]).to_lowercase().as_str(),
            "filter" | "production" | "phone"
        )
}
const CAST_PREFIX: &str = "airarco_cast_";

/// The only destination of the redirected playback streams is a temporary
/// sink. Capture its monitor explicitly so a default change cannot cause echo.
pub(crate) struct CastRoute {
    previous: String,
    sink: String,
    module: String,
}

impl CastRoute {
    pub(crate) fn open() -> Result<Self> {
        let _lock = audio_lock()?;
        let previous = run("pactl", &["get-default-sink"])?;
        ensure!(
            !previous.is_empty() && !previous.starts_with(CAST_PREFIX),
            "Ya se está enviando audio a otra pantalla."
        );
        let sink = format!("{CAST_PREFIX}{}", uuid::Uuid::new_v4().simple());
        let name = format!("sink_name={sink}");
        let mut args = vec![
            "load-module",
            "module-null-sink",
            &name,
            "rate=44100",
            "channels=2",
            "sink_properties=device.description=AirArco_TV",
        ];
        // Native PulseAudio may buffer up to two seconds for rewinds. The
        // monitor feeds a live stream, so request low latency when available.
        let module = if matches!(AudioServer::detect(), AudioServer::PulseAudio) {
            args.push("norewinds=true");
            run("pactl", &args).or_else(|_| {
                // Older modules reject the extra option.
                args.pop();
                run("pactl", &args)
            })
        } else {
            run("pactl", &args)
        }
        .context("El servidor de audio no permite crear una salida exclusiva para la TV.")?;
        let route = Self {
            previous,
            sink,
            module,
        };
        let result = route.activate();
        drop(_lock);
        result?;
        Ok(route)
    }
    fn activate(&self) -> Result<()> {
        for _ in 0..25 {
            let sinks = pulse("sinks")?;
            if sinks.iter().any(|s| s["name"] == self.sink) {
                let current = default_sink();
                ensure!(
                    current == self.previous || current == self.sink,
                    "La salida de audio cambió durante la conexión."
                );
                // A server can select the newly loaded sink automatically.
                switch_from(&self.previous, &self.sink, true)?;
                ensure!(
                    default_sink() == self.sink,
                    "No se pudo redirigir el audio a la TV."
                );
                return Ok(());
            }
            sleep(Duration::from_millis(40));
        }
        bail!("No se pudo preparar la salida exclusiva para la TV.")
    }
    pub(crate) fn monitor(&self) -> String {
        format!("{}.monitor", self.sink)
    }
}

// A successful move request is asynchronous on PipeWire. Keep the temporary
// sink alive until the player's links have moved, including when waking a
// suspended hardware output. Track the client as well as the stream index.
struct ReturningPlayers {
    sink: u64,
    players: Vec<(u64, Option<u64>)>,
}

impl ReturningPlayers {
    fn snapshot(name: &str) -> Result<Self> {
        let sink = pulse("sinks")?
            .iter()
            .find(|s| s["name"] == name)
            .and_then(|s| s["index"].as_u64())
            .context("Ya no existe la salida de la TV.")?;
        let players = pulse("sink-inputs")?
            .iter()
            .filter(|s| s["sink"] == sink && normal_stream(s))
            .filter_map(|s| Some((s["index"].as_u64()?, s["client"].as_u64())))
            .collect();
        Ok(Self { sink, players })
    }

    fn pending(&self, stream: &Value) -> Option<u64> {
        let id = stream["index"].as_u64()?;
        let output = stream["sink"].as_u64()?;
        // PA_INVALID_INDEX means the stream survived but lost its output.
        // Never reclaim a stream the user has sent elsewhere.
        ((output == self.sink || output == u64::from(u32::MAX))
            && self.players.contains(&(id, stream["client"].as_u64()))
            && normal_stream(stream))
        .then_some(id)
    }

    fn settle(&self, target: &str) {
        if self.players.is_empty() {
            return;
        }
        for delay in [60, 90, 160, 300, 450] {
            sleep(Duration::from_millis(delay));
            if default_sink() != target {
                return;
            }
            let Ok(streams) = pulse("sink-inputs") else {
                continue;
            };
            let mut waiting = false;
            for id in streams.iter().filter_map(|s| self.pending(s)) {
                waiting = true;
                let _ = run("pactl", &["move-sink-input", &id.to_string(), target]);
            }
            if !waiting {
                return;
            }
        }
    }
}

impl Drop for CastRoute {
    fn drop(&mut self) {
        let _guard = audio_lock().ok();
        // Do not undo another routing decision or unload a reused module ID.
        let owns = run("pactl", &["list", "short", "modules"]).is_ok_and(|modules| {
            modules.lines().any(|line| {
                let mut fields = line.split('\t');
                fields.next() == Some(self.module.as_str())
                    && fields.next() == Some("module-null-sink")
                    && fields.next().is_some_and(|args| {
                        args.split_whitespace()
                            .any(|part| part.strip_prefix("sink_name=") == Some(&self.sink))
                    })
            })
        });
        if !owns {
            return;
        }
        let players = ReturningPlayers::snapshot(&self.sink).ok();
        let mut target = default_sink();
        if target == self.sink {
            target.clone_from(&self.previous);
            let _ = switch_from(&self.sink, &target, false);
        }
        if let Some(players) = &players {
            players.settle(&target);
        }
        unload(&self.module);
        // Some session managers detach links on module removal even when
        // the move initially succeeded. Recheck the same players only.
        if let Some(players) = players {
            players.settle(&target);
        }
    }
}

fn switch(target: &str) -> Result<()> {
    switch_from(&default_sink(), target, false)
}
fn switch_from(old: &str, target: &str, exclusive: bool) -> Result<()> {
    if old == target {
        return Ok(());
    }
    let previous = pulse("sinks")?
        .iter()
        .find(|s| s["name"] == old)
        .and_then(|s| s["index"].as_u64());
    let inputs = pulse("sink-inputs")?;
    run("pactl", &["set-default-sink", target])?;
    for s in inputs
        .iter()
        .filter(|s| previous.is_some() && s["sink"].as_u64() == previous && normal_stream(s))
    {
        if let Some(i) = s["index"].as_u64()
            && run("pactl", &["move-sink-input", &i.to_string(), target]).is_err()
            && exclusive
            && pulse("sink-inputs")?
                .iter()
                .any(|input| input["index"] == i && input["sink"].as_u64() == previous)
        {
            bail!(
                "Una aplicación sigue usando la salida local. Selecciona la salida predeterminada en esa aplicación."
            );
        }
    }
    Ok(())
}
fn unload(id: &str) {
    let _ = run("pactl", &["unload-module", id]);
}
fn safe(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}
fn create_mix(ids: &[String], name: &str, server: AudioServer) -> Result<String> {
    ensure!(
        ids.iter().all(|n| safe(n)),
        "Nombre de salida incompatible con la mezcla de audio."
    );
    let sink = format!("sink_name={name}");
    let key = if server == AudioServer::PulseAudio {
        "slaves"
    } else {
        "sinks"
    };
    let members = format!("{key}={}", ids.join(","));
    let mut args = vec![
        "load-module",
        "module-combine-sink",
        &sink,
        &members,
        "rate=44100",
        "channels=2",
        "sink_properties=device.description=AirArco",
    ];
    if server == AudioServer::PipeWire {
        args.push("latency_compensate=true");
    }
    let mid = run("pactl", &args)?;
    for _ in 0..20 {
        sleep(Duration::from_millis(100));
        if pulse("sinks").is_ok_and(|ss| ss.iter().any(|s| s["name"] == name)) {
            return Ok(mid);
        }
    }
    unload(&mid);
    bail!("{} no pudo preparar la salida múltiple.", server.label())
}
fn route(ids: &[String], native: bool) -> Result<String> {
    ensure!(
        !ids.is_empty() && ids.iter().enumerate().all(|(i, n)| !ids[..i].contains(n)),
        "Elige salidas diferentes."
    );
    let (mut devices, _, server) = inventory()?;
    ensure!(
        ids.iter().all(|n| devices
            .iter()
            .any(|d| d.id == *n && (ids.len() == 1 || d.air))),
        "Una salida ya no está disponible."
    );
    sonos::enrich(&mut devices);
    let old = default_sink();
    let old_mixes = mixes()?;
    if sonos::managed() {
        if let Err(e) = sonos::release(&devices) {
            // Leaving the LAN should never strand the user on an unavailable output.
            if ids.len() == 1 && devices.iter().any(|d| d.id == ids[0] && !d.air) {
                switch(&ids[0])?;
                return Ok(format!("Salida local. Grupo pendiente: {e}"));
            }
            return Err(e);
        }
        sonos::enrich(&mut devices);
    }
    let selected = ids
        .iter()
        .map(|id| devices.iter().find(|d| d.id == *id).unwrap())
        .collect();
    let plan = crate::multiroom::plan(selected, native, Some(&old))?;
    let outputs = plan
        .outputs
        .iter()
        .map(|d| d.id.clone())
        .collect::<Vec<_>>();
    let mut created = None;
    let target = if outputs.len() > 1 {
        let name = mix_name(&outputs);
        if !old_mixes.contains_key(&name) {
            created = Some(
                create_mix(&outputs, &name, server)
                    .context("No se pudieron agrupar estas salidas. Prueba con una sola.")?,
            );
        }
        name
    } else {
        outputs[0].clone()
    };
    let change = || -> Result<()> {
        // Align dormant RAOP volume with the room before starting a new stream.
        for d in plan.outputs.iter().filter(|d| d.hardware && !d.running) {
            sink_level(&d.id, false, d.volume)?;
            sink_level(&d.id, true, d.muted as u8)?;
        }
        switch(&target)?;
        if let Some(group) = &plan.join {
            sonos::join(group)?;
        }
        Ok(())
    };
    if let Err(e) = change() {
        if plan.join.is_some() {
            let _ = sonos::release(&devices);
        }
        if !old.is_empty() && old != target {
            let _ = switch(&old);
        }
        if let Some(mid) = created {
            unload(&mid);
        }
        return Err(e);
    }
    for (name, (mid, _)) in old_mixes {
        if name != target {
            unload(&mid);
        }
    }
    Ok(if plan.join.is_some() {
        "Grupo nativo activo"
    } else if ids.len() > 1 {
        "Multiroom activo"
    } else {
        "Salida seleccionada"
    }
    .into())
}
fn sink_level(id: &str, mute: bool, value: u8) -> Result<()> {
    if mute {
        run("pactl", &["set-sink-mute", id, &value.to_string()])?;
    } else {
        run("pactl", &["set-sink-volume", id, &format!("{value}%")])?;
    }
    Ok(())
}
fn level(id: &str, mute: bool, value: u8) -> Result<()> {
    let mut d = inventory()?
        .0
        .into_iter()
        .find(|d| d.id == id)
        .context("Salida desconectada")?;
    sonos::enrich(std::slice::from_mut(&mut d));
    sink_level(id, mute, value)?;
    if d.hardware {
        sonos::level(&d, mute, value)?;
    }
    Ok(())
}
fn audio_lock() -> Result<std::fs::File> {
    let lock = std::fs::File::create(config::runtime_dir()?.join("airarco-audio.lock"))?;
    lock.lock()?;
    Ok(lock)
}
pub fn execute(action: Action) -> Result<String> {
    let _lock = audio_lock()?;
    match action {
        Action::Refresh => {}
        Action::Reconcile => {
            if sonos::managed() {
                let mut ds = inventory()?.0;
                sonos::enrich(&mut ds);
                sonos::reconcile(&ds, &default_sink())?;
            }
        }
        Action::Setup => {
            let (devices, loaded, server) = inventory()?;
            return config::configure(loaded || devices.iter().any(|d| d.air), server);
        }
        Action::Route(ids, native) => return route(&ids, native),
        Action::Release => {
            let mut devices = inventory()?.0;
            sonos::enrich(&mut devices);
            sonos::release(&devices)?;
        }
        Action::Volume(id, n) => level(&id, false, n.min(100))?,
        Action::Mute(id, m) => level(&id, true, m as u8)?,
        Action::Startup(v) => config::startup(v)?,
    }
    Ok(String::new())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn mix_is_order_independent() {
        assert_eq!(
            mix_name(&["one".into(), "two".into()]),
            mix_name(&["two".into(), "one".into()])
        );
        assert!(!safe("foo,bar"));
        assert!(!safe("sink args=extra"));
    }
    #[test]
    fn pulse_receiver() {
        let device = describe(
            &json!({
                "name":"raop_output.Office.local",
                "driver":"module-raop-sink.c",
                "flags":["NETWORK","HW_VOLUME_CTRL"],
                "properties":{"device.string":"192.0.2.21:7000"},
                "volume":{"left":{"value":65536}}
            }),
            &Value::Null,
        )
        .unwrap();
        assert!(device.air && device.server_volume && device.mac.is_empty());
        assert_eq!(device.ip, Some(std::net::Ipv4Addr::new(192, 0, 2, 21)));
    }
    #[test]
    fn reads_node_properties_when_the_module_metadata_is_missing() {
        let device = describe(&json!({
            "name":"living-room",
            "properties":{"device.api":"raop","raop.ip":"192.168.1.9","raop.hostname":"Sonos-AA1122334455.local.","device.product.name":"Arc"},
            "volume":{"left":{"value":32768}}
        }), &Value::Null).unwrap();
        assert!(device.air);
        assert_eq!(device.ip, Some(std::net::Ipv4Addr::new(192, 168, 1, 9)));
        assert_eq!(device.mac, "AA1122334455");
        assert_eq!(device.model, "Sonos Arc");
    }

    #[test]
    fn generic_receiver() {
        let d=describe(&json!({"name":"raop_sink.example","description":"Studio","volume":{"left":{"value":32768}}}),&Value::Null).unwrap();
        assert!(d.air && d.mac.is_empty());
        assert_eq!(d.volume, 50);
    }
    #[test]
    fn retry_unlinked_cast_players_without_overriding_other_routes() {
        let cast = ReturningPlayers {
            sink: 785,
            players: vec![(756, Some(90))],
        };
        let mut input = json!({"index":756,"client":90,"sink":785,"properties":{}});
        assert_eq!(cast.pending(&input), Some(756));
        input["sink"] = json!(u32::MAX);
        assert_eq!(cast.pending(&input), Some(756));
        input["client"] = json!(91);
        assert_eq!(cast.pending(&input), None);
        input["client"] = json!(90);
        input["sink"] = json!(54);
        assert_eq!(cast.pending(&input), None);
        input["index"] = json!(757);
        input["sink"] = json!(u32::MAX);
        assert_eq!(cast.pending(&input), None);
    }
    #[test]
    fn skip_internal_streams() {
        assert!(!normal_stream(
            &json!({"properties":{"node.virtual":"true"}})
        ));
        assert!(normal_stream(
            &json!({"properties":{"application.name":"Firefox"}})
        ));
    }
}
