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
    if name.starts_with(PREFIX)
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
        .find(|d| d.id == default)
        .and_then(|d| d.room.clone())
        .map(|r| r.members)
        .unwrap_or_default();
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
fn switch(target: &str) -> Result<()> {
    let old = default_sink();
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
        if let Some(i) = s["index"].as_u64() {
            let _ = run("pactl", &["move-sink-input", &i.to_string(), target]);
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
    let mut group = ids
        .iter()
        .map(|id| devices.iter().find(|d| d.id == *id).unwrap())
        .collect::<Vec<_>>();
    let use_sonos = native && ids.len() > 1 && group.iter().all(|d| d.room.is_some());
    let mut target = ids[0].clone();
    let mut created = None;
    if use_sonos {
        let primary = group
            .iter()
            .position(|d| {
                d.room
                    .as_ref()
                    .is_some_and(|r| r.id == r.leader && r.members.len() > 1)
            })
            .or_else(|| group.iter().position(|d| d.id == old));
        if let Some(i) = primary {
            group.swap(0, i);
        }
        sonos::validate(&group)?;
        target = group[0].id.clone();
    } else if ids.len() > 1 {
        ensure!(
            !group
                .iter()
                .any(|d| d.room.as_ref().is_some_and(|r| r.members.len() > 1)),
            "Separa el grupo Sonos antes de duplicar el audio."
        );
        target = mix_name(ids);
        if !old_mixes.contains_key(&target) {
            created = Some(create_mix(ids, &target, server)?);
        }
    }
    let change = || -> Result<()> {
        // Align dormant RAOP volume with the room before starting a new stream.
        for d in group
            .iter()
            .filter(|d| d.hardware && !d.running && (!use_sonos || d.id == target))
        {
            sink_level(&d.id, false, d.volume)?;
            sink_level(&d.id, true, d.muted as u8)?;
        }
        switch(&target)?;
        if use_sonos {
            sonos::join(&group)?;
        }
        Ok(())
    };
    if let Err(e) = change() {
        if use_sonos {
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
    Ok(if use_sonos {
        "Grupo Sonos activo"
    } else if ids.len() > 1 {
        "Salida múltiple activa"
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
pub fn execute(action: Action) -> Result<String> {
    let lock = std::fs::File::create(config::runtime_dir()?.join("airarco-audio.lock"))?;
    lock.lock()?;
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
                "properties":{"device.string":"192.0.2.21:7000"},
                "volume":{"left":{"value":65536}}
            }),
            &Value::Null,
        )
        .unwrap();
        assert!(device.air && device.mac.is_empty());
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
    fn skip_internal_streams() {
        assert!(!normal_stream(
            &json!({"properties":{"node.virtual":"true"}})
        ));
        assert!(normal_stream(
            &json!({"properties":{"application.name":"Firefox"}})
        ));
    }
}
