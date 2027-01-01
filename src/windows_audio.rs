//! A single worker owns group membership and routing. Discovery never blocks
//! the tray, and only an explicit Route command starts capturing audio.
use crate::{
    device::Device,
    discovery,
    sender::{self, Session, Target},
    sonos, windows_capture as capture,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use windows_registry::CURRENT_USER;

const LOCAL: &str = "local";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
static DATA: OnceLock<PathBuf> = OnceLock::new();

pub fn state_dir() -> PathBuf {
    DATA.get().expect("initialized audio worker").clone()
}

pub fn startup(path: &Path, enabled: bool) -> Result<()> {
    let key = CURRENT_USER.create(RUN)?;
    if enabled {
        key.set_string(
            "AirArco",
            format!("\"{}\" --tray", path.to_str().context("Ruta no válida")?),
        )?;
    } else if key.get_string("AirArco").is_ok() {
        key.remove_value("AirArco")?;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Action {
    Refresh,
    Route(Vec<String>),
    Release,
    Volume(String, u8),
    Mute(String, bool),
    Native(bool),
    Startup(bool),
    Source(Option<String>),
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct View {
    pub devices: Vec<Device>,
    pub native: bool,
    pub managed: bool,
    pub busy: bool,
    pub connecting: Vec<String>,
    pub scanning: bool,
    pub startup: bool,
    pub sources: Vec<(String, String)>,
    pub source: Option<String>,
    pub warning: Option<String>,
}

#[derive(Clone)]
struct Speaker {
    target: Target,
    identity: Option<crate::video::Display>,
}

struct Discovery {
    speakers: Vec<(Device, Speaker)>,
    sources: Vec<(String, String)>,
}

fn receiver(d: &discovery::Receiver) -> Option<(Device, Speaker)> {
    let (endpoint, modern) = d.audio_endpoint()?;
    let std::net::SocketAddr::V4(addr) = endpoint else {
        return None;
    };
    let id = if d.mac.is_empty() {
        addr.to_string()
    } else {
        d.mac.clone()
    };
    let identity = modern.then(|| crate::video::Display::for_audio(d, endpoint, &id));
    Some((
        Device {
            needs_pairing: identity.as_ref().is_some_and(|i| i.pin && !i.paired),
            id,
            title: d.name.clone(),
            air: true,
            ip: Some(*addr.ip()),
            mac: d.mac.clone(),
            model: d.model.clone(),
            volume: 100,
            ..Device::default()
        },
        Speaker {
            target: Target {
                addr: endpoint,
                modern,
            },
            identity,
        },
    ))
}

fn discover() -> Result<Discovery> {
    let found =
        discovery::scan(Duration::from_secs(3)).context("No se pudo buscar altavoces AirPlay.")?;
    let mut speakers: Vec<_> = found.iter().filter_map(receiver).collect();
    let mut seen = HashSet::new();
    speakers.retain(|(d, _)| seen.insert(d.id.clone()));
    speakers.sort_by(|a, b| a.0.title.cmp(&b.0.title));
    speakers.truncate(64);
    let mut devices: Vec<_> = speakers.iter().map(|p| p.0.clone()).collect();
    sonos::enrich(&mut devices);
    for ((d, _), updated) in speakers.iter_mut().zip(devices) {
        *d = updated;
    }
    Ok(Discovery {
        speakers,
        sources: capture::endpoints().unwrap_or_default(),
    })
}

fn local() -> Device {
    let (volume, muted) = capture::local_level().unwrap_or_default();
    Device {
        id: LOCAL.into(),
        title: "Este equipo".into(),
        volume,
        muted,
        ..Device::default()
    }
}

fn gain(d: &Device) -> u8 {
    if d.hardware {
        100
    } else if d.muted {
        0
    } else {
        d.volume
    }
}

struct Playback {
    stop: Arc<AtomicBool>,
    task: thread::JoinHandle<()>,
    levels: HashMap<String, Arc<AtomicU8>>,
    ids: Vec<String>,
}

impl Playback {
    fn finish(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.task.join();
    }
}

type Streams = Vec<(Session, Arc<AtomicU8>)>;

fn play(
    streams: Streams,
    stop: &AtomicBool,
    source: Option<&str>,
    time: cidermill_airplay::audio::SendTimeline,
) -> Result<()> {
    thread::scope(|scope| {
        // Each receiver may take time to reply to RTSP feedback. Bound latency
        // and memory instead of accumulating audio during a disconnection.
        let mut outputs = Vec::new();
        for (mut session, level) in streams {
            let (tx, rx) = mpsc::sync_channel::<Arc<[i16; sender::SAMPLES]>>(64);
            outputs.push(tx);
            scope.spawn(move || {
                while let Ok(block) = rx.recv() {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let volume = i32::from(level.load(Ordering::Relaxed));
                    let scaled = block.map(|sample| i32::from(sample) * volume / 100);
                    if session.send(time, &scaled).is_err() {
                        break;
                    }
                }
            });
        }
        let mut block = [0i16; sender::SAMPLES];
        let mut filled = 0;
        capture::capture(stop, source, |mut pcm| {
            while !pcm.is_empty() {
                let n = pcm.len().min(block.len() - filled);
                block[filled..filled + n].copy_from_slice(&pcm[..n]);
                filled += n;
                pcm = &pcm[n..];
                if filled == block.len() {
                    let packet = Arc::new(block);
                    for output in &outputs {
                        output.try_send(packet.clone()).map_err(|_| {
                            anyhow::anyhow!("Se perdió la conexión con el altavoz.")
                        })?;
                    }
                    filled = 0;
                }
            }
            Ok(())
        })
    })
}

enum Message {
    Command(Action),
    Found(Result<Discovery>, u64),
    Finished(u64, String),
    Reconcile(u64),
    Quit,
}

struct Worker {
    tx: mpsc::Sender<Message>,
    view: View,
    targets: HashMap<String, Speaker>,
    shutdown: Arc<AtomicBool>,
    playback: Option<Playback>,
    generation: u64,
}

impl Worker {
    fn mark_active(&mut self) {
        self.view.managed = sonos::managed();
        for d in &mut self.view.devices {
            d.active = self
                .playback
                .as_ref()
                .map_or(!d.air, |p| p.ids.contains(&d.id));
            d.running = d.active && d.air;
        }
    }

    fn replace(&mut self, found: Discovery) {
        let mut devices = vec![local()];
        let mut targets = HashMap::new();
        for (mut d, target) in found.speakers {
            if let Some(old) = self.view.devices.iter().find(|old| old.id == d.id)
                && !old.hardware
                && !d.hardware
            {
                (d.volume, d.muted) = (old.volume, old.muted);
            }
            targets.insert(d.id.clone(), target);
            devices.push(d);
        }
        // A transient multicast miss mustn't remove Stop or the active room.
        for d in self.view.devices.iter().filter(|d| d.air && d.active) {
            if !targets.contains_key(&d.id)
                && let Some(t) = self.targets.get(&d.id)
            {
                devices.push(d.clone());
                targets.insert(d.id.clone(), t.clone());
            }
        }
        self.view.sources = found.sources;
        self.targets = targets;
        self.view.devices = devices;
    }

    fn stop(&mut self) -> Result<()> {
        self.generation += 1;
        if let Some(p) = self.playback.take() {
            p.finish();
            if let Some(device) = self.view.devices.iter_mut().find(|d| !d.air) {
                *device = local();
            }
        }
        if sonos::managed() {
            sonos::enrich(&mut self.view.devices);
            sonos::release(&self.view.devices)?;
            sonos::enrich(&mut self.view.devices);
        }
        Ok(())
    }

    fn route(&mut self, mut ids: Vec<String>) -> Result<()> {
        if ids.len() == 1 && ids[0] == LOCAL {
            return self.stop();
        }
        ensure!(
            !ids.is_empty()
                && ids.len() <= 16
                && ids.iter().collect::<HashSet<_>>().len() == ids.len()
                && ids.iter().all(|id| self.targets.contains_key(id)),
            "Elige altavoces disponibles."
        );
        if let Some(id) = &self.view.source {
            ensure!(
                self.view.sources.iter().any(|s| &s.0 == id),
                "La salida de captura ya no está disponible."
            );
        }
        self.stop()?;
        let mut devices = self.view.devices.clone();
        devices.retain(|d| ids.contains(&d.id));
        sonos::enrich(&mut devices);
        let selected = ids
            .iter()
            .map(|id| {
                devices
                    .iter()
                    .find(|d| &d.id == id)
                    .context("Salida no disponible.")
            })
            .collect::<Result<Vec<_>>>()?;
        let plan = crate::multiroom::plan(selected, self.view.native, None)?;
        if let Some(group) = &plan.join {
            ids = group.iter().map(|d| d.id.clone()).collect();
        }
        let mut levels = HashMap::new();
        let base = sender::origin();
        let streams: Streams = thread::scope(|scope| -> Result<_> {
            let mut jobs = Vec::new();
            for d in &plan.outputs {
                let speaker = &self.targets[&d.id];
                // Keep concurrent connections, but never show competing PIN prompts.
                let verified = if let Some(identity) = &speaker.identity {
                    identity.audio_channel(&self.shutdown)?
                } else {
                    None
                };
                let target = speaker.target;
                let level = Arc::new(AtomicU8::new(gain(d)));
                levels.insert(d.id.clone(), level.clone());
                jobs.push(scope.spawn(move || -> Result<_> {
                    let session = Session::connect(target, base, verified)
                        .with_context(|| format!("No se pudo conectar a {}.", d.title))?;
                    Ok((session, level))
                }));
            }
            jobs.into_iter()
                .map(|job| job.join().expect("sender thread"))
                .collect()
        })?;
        for device in &mut self.view.devices {
            if levels.contains_key(&device.id) {
                device.needs_pairing = false;
            }
        }
        if let Some(group) = &plan.join
            && let Err(err) = sonos::join(group)
        {
            let _ = sonos::release(&devices);
            return Err(err);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let generation = self.generation;
        let tx = self.tx.clone();
        let source = self.view.source.clone();
        let task = thread::spawn(move || {
            let result = play(streams, &flag, source.as_deref(), sender::timeline(base));
            if !flag.load(Ordering::Acquire) {
                let msg = result
                    .err()
                    .map_or_else(|| "Se detuvo el audio.".to_string(), |e| e.to_string());
                let _ = tx.send(Message::Finished(generation, msg));
            }
        });
        self.playback = Some(Playback {
            stop,
            task,
            levels,
            ids,
        });
        if plan.join.is_some() {
            let tx = self.tx.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(5));
                let _ = tx.send(Message::Reconcile(generation));
            });
        }
        Ok(())
    }

    fn level(&mut self, id: String, mute: bool, value: u8) -> Result<()> {
        let d = self
            .view
            .devices
            .iter_mut()
            .find(|d| d.id == id)
            .context("Salida no disponible.")?;
        if !d.air {
            capture::set_local_level(mute, value)?;
            (d.volume, d.muted) = capture::local_level()?;
            return Ok(());
        }
        if d.hardware {
            sonos::level(d, mute, value)?;
        }
        if mute {
            d.muted = value != 0;
        } else {
            d.volume = value;
        }
        if let Some(level) = self.playback.as_ref().and_then(|p| p.levels.get(&id)) {
            level.store(gain(d), Ordering::Relaxed);
        }
        Ok(())
    }

    fn handle(&mut self, msg: Message) -> Result<()> {
        match msg {
            Message::Command(Action::Refresh) => {
                if !self.view.scanning {
                    self.view.scanning = true;
                    let tx = self.tx.clone();
                    let generation = self.generation;
                    thread::spawn(move || {
                        let _ = tx.send(Message::Found(discover(), generation));
                    });
                }
            }
            Message::Found(found, generation) => {
                self.view.scanning = false;
                if generation == self.generation {
                    self.replace(found?);
                }
            }
            Message::Command(Action::Route(ids)) => self.route(ids)?,
            Message::Command(Action::Release) => self.stop()?,
            Message::Command(Action::Volume(id, v)) => self.level(id, false, v.min(100))?,
            Message::Command(Action::Mute(id, m)) => self.level(id, true, m as u8)?,
            Message::Command(Action::Startup(on)) => {
                startup(&env::current_exe()?, on)?;
                self.view.startup = on;
            }
            Message::Command(Action::Native(on)) => {
                let file = state_dir().join("independent");
                if on && file.exists() {
                    fs::remove_file(&file)?;
                }
                if !on {
                    fs::create_dir_all(state_dir())?;
                    fs::write(file, "")?;
                }
                self.view.native = on;
            }
            Message::Command(Action::Source(id)) => {
                ensure!(
                    self.playback.is_none(),
                    "Detén el audio para cambiar la fuente."
                );
                ensure!(
                    id.as_ref()
                        .is_none_or(|id| self.view.sources.iter().any(|s| &s.0 == id)),
                    "Fuente no disponible."
                );
                self.view.source = id;
            }
            Message::Reconcile(g) if g == self.generation => {
                if let Some(p) = &self.playback {
                    sonos::enrich(&mut self.view.devices);
                    sonos::reconcile(&self.view.devices, &p.ids[0])?;
                }
            }
            Message::Finished(g, reason) if g == self.generation => {
                self.stop()?;
                bail!("{reason}");
            }
            _ => {}
        }
        Ok(())
    }
}

pub struct Controller {
    shutdown: Arc<AtomicBool>,
    tx: mpsc::Sender<Message>,
    task: thread::JoinHandle<()>,
}

impl Controller {
    pub fn start(report: impl Fn(View) + Send + 'static) -> Result<Self> {
        let data = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .context("Falta LOCALAPPDATA.")?;
        let _ = DATA.set(data.join("AirArco"));
        let (tx, rx) = mpsc::channel();
        let input = tx.clone();
        let shutdown = Arc::new(AtomicBool::new(false));
        let cancelled = shutdown.clone();
        let task = thread::spawn(move || {
            let mut worker = Worker {
                shutdown: cancelled,
                tx: input,
                targets: HashMap::new(),
                playback: None,
                generation: 0,
                view: View {
                    devices: vec![local()],
                    native: !state_dir().join("independent").exists(),
                    startup: CURRENT_USER
                        .open(RUN)
                        .and_then(|k| k.get_string("AirArco"))
                        .is_ok(),
                    ..Default::default()
                },
            };
            worker.mark_active();
            report(worker.view.clone());
            let mut deferred = None;
            while let Some(msg) = deferred.take().or_else(|| rx.recv().ok()) {
                let msg = crate::device::latest_level(msg, &rx, &mut deferred, |msg| match msg {
                    Message::Command(Action::Volume(id, _)) => Some(id),
                    _ => None,
                });
                if matches!(msg, Message::Quit) {
                    break;
                }
                if let Message::Command(a) = &msg
                    && !matches!(a, Action::Refresh)
                {
                    worker.view.warning = None;
                    if !matches!(a, Action::Volume(..)) {
                        if let Action::Route(ids) = a {
                            worker.view.connecting.clone_from(ids);
                        }
                        worker.view.busy = true;
                        report(worker.view.clone());
                    }
                }
                if let Err(err) = worker.handle(msg) {
                    worker.view.warning = Some(err.to_string());
                }
                worker.view.busy = false;
                worker.view.connecting.clear();
                worker.mark_active();
                report(worker.view.clone());
            }
            if worker.playback.is_some() {
                let _ = worker.stop();
            }
        });
        Ok(Self { tx, task, shutdown })
    }
    pub fn request(&self, a: Action) {
        let _ = self.tx.send(Message::Command(a));
    }
    pub fn shutdown(self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = self.tx.send(Message::Quit);
        let _ = self.task.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_the_advertised_audio_protocol() {
        for legacy in [true, false] {
            let d = discovery::Receiver::parse(
                "Room",
                "192.168.1.4:7000".parse().unwrap(),
                legacy,
                |k| (k == "features").then(|| "0x200".into()),
            )
            .unwrap();
            assert_eq!(receiver(&d).unwrap().1.target.modern, !legacy);
            assert!(
                receiver(&discovery::Receiver {
                    restricted: true,
                    ..d
                })
                .is_none()
            );
        }
    }

    #[test]
    fn protected_audio_and_video_use_the_same_identity() {
        let r = discovery::Receiver::parse(
            "Living room",
            "192.168.2.3:7000".parse().unwrap(),
            false,
            |key| match key {
                "features" => Some("0x280,0x10000".into()),
                "deviceid" => Some("AA:BB:CC:DD:EE:FF".into()),
                "pin" => Some("1".into()),
                _ => None,
            },
        )
        .unwrap();
        let (device, speaker) = receiver(&r).unwrap();
        let identity = speaker.identity.unwrap();
        assert!(identity.pin && speaker.target.modern);
        assert_eq!(device.needs_pairing, !identity.paired);
        assert_eq!(identity.id, "hap-AABBCCDDEEFF");
    }

    #[test]
    fn hardware_and_software_gain_are_never_applied_twice() {
        let mut device = Device {
            volume: 37,
            ..Default::default()
        };
        assert_eq!(gain(&device), 37);
        device.muted = true;
        assert_eq!(gain(&device), 0);
        device.hardware = true;
        assert_eq!(gain(&device), 100);
    }
}
