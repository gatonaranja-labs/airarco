//! User-approved video sessions. The persistent agent owns discovery, pairing
//! and the sender, so dismissing a popup never interrupts playback.
#[cfg(target_os = "linux")]
mod avahi;
mod calibration;
mod dialogs;
mod edits;
mod http;
mod media;
mod mirror;
mod output;
pub(crate) use mirror::{Events, start_clock};
mod pairing;
mod playback;
pub(crate) mod prompt;
#[cfg(test)]
mod receiver_test;
mod share;
mod wire;
use crate::discovery;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use url::Url;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Display {
    pub name: String,
    endpoint: std::net::SocketAddr,
    pub id: String,
    password: bool,
    modern: bool,
    direct: bool,
    pub mirror: bool,
    #[serde(default)]
    pub audio: bool,
    pub model: String,
    pub paired: bool,
    pub pin: bool,
    pub restricted: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum Mode {
    Audio,
    File,
    Url,
    Mirror,
    Pair,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Request {
    Scan,
    Select(String),
    Start(String, Mode),
    Stop,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct View {
    pub devices: Vec<Display>,
    #[serde(default)]
    pub groups: Vec<crate::multiroom::Hint>,
    pub selected: Option<String>,
    pub scanning: bool,
    pub active: bool,
    #[serde(default)]
    pub audio_only: bool,
    #[serde(default)]
    pub audio_ready: bool,
    pub status: String,
    pub warning: Option<String>,
}

enum Input {
    File(PathBuf),
    Url(String),
}

fn include_display(d: discovery::Receiver) -> Option<Display> {
    use cidermill_airplay::Features;
    if !d.supports_video() {
        return None;
    }
    let direct = d.features.contains(Features::VIDEO_V1);
    let mirror = d.features.contains(Features::SCREEN);
    let modern = !direct || d.has_modern_pairing();
    let audio = modern
        && d.audio_endpoint()
            .is_some_and(|(addr, modern)| modern && addr == d.addr);
    let id = if d.mac.is_empty() {
        d.addr.to_string()
    } else {
        d.mac
    };
    let id = format!("{}-{id}", if modern { "hap" } else { "legacy" });
    Some(Display {
        name: d.name,
        endpoint: d.addr,
        model: if d.model.is_empty() {
            "AirPlay".into()
        } else {
            d.model
        },
        pin: d.pin || d.password,
        password: d.password,
        restricted: d.restricted,
        paired: pairing::path(&id).is_ok_and(|p| p.is_file()),
        id,
        modern,
        direct,
        mirror: mirror && modern,
        audio,
    })
}

// A speaker can share an AirPlay 2 identity with the display on the same device.
#[cfg(windows)]
impl Display {
    pub(crate) fn for_audio(
        d: &discovery::Receiver,
        endpoint: std::net::SocketAddr,
        id: &str,
    ) -> Self {
        let id = format!("hap-{id}");
        Self {
            name: d.name.clone(),
            endpoint,
            paired: pairing::path(&id).is_ok_and(|p| p.is_file()),
            id,
            password: d.password,
            pin: d.password || d.pin,
            modern: true,
            direct: false,
            mirror: false,
            audio: true,
            model: d.model.clone(),
            restricted: d.restricted,
        }
    }

    pub(crate) fn audio_channel(
        &self,
        stop: &AtomicBool,
    ) -> Result<Option<cidermill_airplay::ControlChannel>> {
        let path = pairing::path(&self.id)?;
        if !self.pin && !path.try_exists()? {
            return Ok(None);
        }
        let channel = pairing::authorized(self, &path, false, || {
            let kind = if self.password {
                dialogs::Ask::Password
            } else {
                dialogs::Ask::Pin
            };
            dialogs::ask(kind, &self.name, stop)
        })?
        .context("Enlace cancelado.")?;
        Ok(Some(channel))
    }
}

fn discover() -> Result<(Vec<Display>, Vec<crate::multiroom::Hint>)> {
    #[cfg(target_os = "linux")]
    let avahi = thread::spawn(|| crate::config::run("avahi-browse", &["-rtpk", "_airplay._tcp"]));
    let found = discovery::scan(Duration::from_secs(3));
    let failed = found.is_err();
    let records = found.unwrap_or_default();
    #[cfg(target_os = "linux")]
    let mut records = records;
    #[cfg(target_os = "linux")]
    if let Ok(Ok(lines)) = avahi.join() {
        records = discovery::combine(
            records
                .into_iter()
                .chain(lines.lines().filter_map(avahi::parse)),
        );
    }
    let groups = crate::multiroom::hints(&records);
    let mut devices: Vec<_> = records.into_iter().filter_map(include_display).collect();
    ensure!(
        !failed || !devices.is_empty(),
        "No se pudo buscar pantallas."
    );
    devices.sort_by(|a, b| (&a.name, a.endpoint).cmp(&(&b.name, b.endpoint)));
    let mut ids = std::collections::HashSet::new();
    devices.retain(|d| ids.insert(d.id.clone()));
    let mut counts = std::collections::HashMap::new();
    for d in &devices {
        *counts.entry(d.name.clone()).or_insert(0) += 1;
    }
    for d in &mut devices {
        if counts[&d.name] > 1 {
            d.name = format!("{} · {}", d.name, d.endpoint);
        }
    }
    Ok((devices, groups))
}
#[derive(Clone)]
pub enum Choice {
    Audio(String),
    Group(Vec<String>),
    Video(Request),
}

#[derive(Clone)]
pub struct MenuDevice {
    pub label: String,
    pub actions: Vec<(&'static str, Choice)>,
    pub screen: bool,
}

impl View {
    pub fn stop_label(&self) -> &'static str {
        if self.audio_only {
            "Detener audio"
        } else {
            "Detener vídeo"
        }
    }
    pub fn menu(&self, devices: &[crate::device::Device]) -> Vec<MenuDevice> {
        let mut rows = self.destinations(devices);
        rows.extend(
            devices
                .iter()
                .enumerate()
                .filter(|(_, d)| !d.air)
                .map(|s| Destination {
                    speaker: Some(s),
                    display: None,
                }),
        );
        let mut menu: Vec<_> = rows
            .into_iter()
            .map(|row| {
                let mut actions = Vec::new();
                let mut label = String::new();
                let mut active = false;
                if let Some((_, d)) = row.speaker {
                    label = if d.needs_pairing && !d.active {
                        format!("{} · Enlazar", d.title)
                    } else {
                        d.title.clone()
                    };
                    active = d.active && !self.audio_only;
                    if row.display.is_none() || !self.active || self.selected() != row.display {
                        actions.push((
                            if row.display.is_some() {
                                "Solo audio"
                            } else {
                                "Reproducir audio"
                            },
                            Choice::Audio(d.id.clone()),
                        ));
                    }
                }
                if let Some(d) = row.display {
                    let status = if d.restricted {
                        "Solo Casa"
                    } else if d.needs_pairing() {
                        "Enlazar"
                    } else if d.audio || row.speaker.is_some() {
                        "Audio y vídeo"
                    } else {
                        "Vídeo"
                    };
                    label = format!("{} · {status}", d.name);
                    if self.active {
                        if self.selected.as_ref() == Some(&d.id) {
                            active = true;
                            actions.push((self.stop_label(), Choice::Video(Request::Stop)));
                        }
                    } else {
                        for (label, mode) in d.actions(row.speaker.is_some()) {
                            actions
                                .push((label, Choice::Video(Request::Start(d.id.clone(), mode))));
                        }
                    }
                }
                if active {
                    label.insert_str(0, "✓  ");
                }
                MenuDevice {
                    label,
                    actions,
                    screen: row.display.is_some(),
                }
            })
            .collect();
        let all: Vec<_> = devices
            .iter()
            .filter(|d| d.air)
            .map(|d| d.id.clone())
            .collect();
        if all.len() > 1 {
            let mut covered = false;
            for group in crate::multiroom::shortcuts(devices, &self.groups) {
                covered |= group.ids.len() == all.len();
                menu.push(MenuDevice {
                    label: format!("Grupo · {}", group.label),
                    screen: false,
                    actions: vec![("Reproducir", Choice::Group(group.ids))],
                });
            }
            if !covered {
                menu.push(MenuDevice {
                    label: "Reproducir en todos".into(),
                    screen: false,
                    actions: vec![("Reproducir", Choice::Group(all))],
                });
            }
        }
        menu
    }
}

impl Display {
    pub fn needs_pairing(&self) -> bool {
        !self.paired && !self.restricted && (self.pin || self.modern)
    }
    // Windows routes these devices through the normal WASAPI endpoint
    // selector. On Linux a paired TV can be absent from the RAOP sinks.
    pub fn standalone_audio(&self, dual: bool) -> bool {
        cfg!(target_os = "linux") && self.audio && self.modern && !self.restricted && !dual
    }
    pub fn actions(&self, dual: bool) -> Vec<(&'static str, Mode)> {
        if self.restricted {
            return vec![];
        }
        let mut actions = vec![("Abrir archivo", Mode::File), ("Abrir enlace", Mode::Url)];
        if self.standalone_audio(dual) {
            actions.insert(0, ("Solo audio", Mode::Audio));
        }
        if self.mirror {
            actions.push(("Duplicar pantalla", Mode::Mirror));
        }
        actions.push((
            if self.paired {
                "Volver a enlazar"
            } else {
                "Enlazar pantalla"
            },
            Mode::Pair,
        ));
        actions
    }
    fn matches(&self, d: &crate::device::Device) -> bool {
        if !d.air {
            return false;
        }
        let mac = self.id.split_once('-').map(|(_, m)| m).unwrap_or("");
        if mac.len() == 12 && !d.mac.is_empty() {
            return mac.eq_ignore_ascii_case(&d.mac.replace([':', '-'], ""));
        }
        d.ip.is_some_and(|ip| self.endpoint.ip() == ip)
    }
}

pub struct Destination<'a> {
    pub speaker: Option<(usize, &'a crate::device::Device)>,
    pub display: Option<&'a Display>,
}

impl View {
    // A TV's audio advertisement alone cannot establish volume control.
    pub fn adjustable(&self, d: &crate::device::Device) -> bool {
        d.hardware || d.server_volume || !self.devices.iter().any(|tv| tv.matches(d))
    }

    // An audio and video service for the same hardware share a single row.
    // Friendly names are not identities, two rooms can use the same name.
    pub fn destinations<'a>(&'a self, audio: &'a [crate::device::Device]) -> Vec<Destination<'a>> {
        let mut rows: Vec<_> = audio
            .iter()
            .enumerate()
            .filter(|(_, d)| d.air)
            .map(|d| Destination {
                speaker: Some(d),
                display: None,
            })
            .collect();
        for display in &self.devices {
            if let Some(row) = rows
                .iter_mut()
                .find(|r| r.display.is_none() && r.speaker.is_some_and(|(_, d)| display.matches(d)))
            {
                row.display = Some(display);
            } else {
                rows.push(Destination {
                    speaker: None,
                    display: Some(display),
                });
            }
        }
        rows
    }
    pub fn selected(&self) -> Option<&Display> {
        self.devices
            .iter()
            .find(|d| Some(&d.id) == self.selected.as_ref())
    }

    fn replace(&mut self, devices: Vec<Display>) {
        self.scanning = false;
        if self.active {
            return;
        }
        self.devices = devices;
        if self.selected().is_none_or(|d| d.restricted) {
            self.selected = None;
        }
    }
}
fn url_input(raw: &str) -> Result<Input> {
    let raw = raw.trim();
    let invalid = "Usa un enlace directo HTTP o HTTPS sin credenciales.";
    ensure!(
        !raw.chars().any(|c| c.is_control() || c.is_whitespace()),
        invalid
    );
    let url = Url::parse(raw).context(invalid)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none(),
        invalid
    );
    Ok(Input::Url(url.to_string()))
}

fn file_input(path: &Path) -> Result<Input> {
    ensure!(path.is_file(), "Elige un archivo de vídeo local.");
    Ok(Input::File(
        path.canonicalize()
            .context("No se pudo abrir el archivo.")?,
    ))
}

type Update = dyn Fn(View) + Send + Sync;
#[derive(Clone)]
pub struct Controller {
    view: Arc<Mutex<View>>,
    cancel: Arc<AtomicBool>,
    send: Arc<Update>,
    job: Arc<Mutex<Option<thread::JoinHandle<()>>>>,
    trial_advance: Option<Duration>,
}

impl Controller {
    pub fn new(send: impl Fn(View) + Send + Sync + 'static) -> Self {
        Self {
            view: Default::default(),
            cancel: Default::default(),
            send: Arc::new(send),
            job: Default::default(),
            trial_advance: None,
        }
    }

    fn change(&self, f: impl FnOnce(&mut View)) {
        let mut view = self.view.lock().unwrap();
        f(&mut view);
        (self.send)(view.clone());
    }

    fn progress(&self, text: &str) {
        self.change(|v| v.status = text.to_owned());
    }

    pub fn request(&self, request: Request) {
        let mut v = self.view.lock().unwrap();
        match request {
            Request::Stop => {
                if !v.active {
                    return;
                }
                self.cancel.store(true, Ordering::Release);
                v.status = "Deteniendo…".into();
            }
            _ if v.active => return,
            Request::Scan => {
                if v.scanning {
                    return;
                }
                v.scanning = true;
                let me = self.clone();
                thread::spawn(move || {
                    let result = discover();
                    me.change(|v| match result {
                        Ok((devices, groups)) => {
                            v.groups = groups;
                            v.replace(devices)
                        }
                        Err(_) => {
                            v.groups.clear();
                            v.scanning = false;
                            v.warning = Some("No se pudo buscar pantallas en la red local.".into());
                        }
                    });
                });
            }
            Request::Select(id) => {
                if !v.devices.iter().any(|d| d.id == id && !d.restricted) {
                    return;
                }
                v.selected = (v.selected.as_ref() != Some(&id)).then_some(id);
                v.warning = None;
                v.status.clear();
            }
            Request::Start(id, mode) => {
                let Some(display) = v
                    .devices
                    .iter()
                    .find(|d| {
                        d.id == id
                            && !d.restricted
                            && (mode != Mode::Mirror || d.mirror)
                            && (mode != Mode::Audio || d.standalone_audio(false))
                    })
                    .cloned()
                else {
                    return;
                };
                v.selected = Some(id);
                v.active = true;
                v.audio_only = mode == Mode::Audio;
                v.audio_ready = false;
                v.warning = None;
                v.status = "Preparando…".into();
                self.cancel.store(false, Ordering::Release);
                let me = self.clone();
                *self.job.lock().unwrap() = Some(thread::spawn(move || {
                    let result = me.run(&display, mode, None);
                    me.change(|v| {
                        v.active = false;
                        if v.audio_only {
                            v.selected = None;
                        }
                        v.audio_only = false;
                        v.audio_ready = false;
                        v.status.clear();
                        if !me.cancelled() {
                            match result {
                                Err(e) => v.warning = Some(e.to_string()),
                                Ok(msg) => v.status = msg.to_string(),
                            }
                        }
                    });
                }));
            }
        }
        (self.send)(v.clone());
    }

    pub fn shutdown(&self) {
        self.cancel.store(true, Ordering::Release);
        let task = self.job.lock().unwrap().take();
        if let Some(job) = task {
            let _ = job.join();
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    fn run(&self, display: &Display, mode: Mode, supplied: Option<Input>) -> Result<&'static str> {
        let input = match (mode, supplied) {
            (_, Some(i)) => Some(i),
            (Mode::File | Mode::Url, None) => {
                let ask = if mode == Mode::File {
                    dialogs::Ask::File
                } else {
                    dialogs::Ask::Url
                };
                let Some(value) = dialogs::ask(ask, &display.name, &self.cancel)? else {
                    return Ok("");
                };
                Some(if mode == Mode::File {
                    file_input(Path::new(&value))?
                } else {
                    url_input(&value)?
                })
            }
            _ => None,
        };
        if self.cancelled() {
            return Ok("");
        }
        ensure!(!display.restricted, "Solo miembros de Casa.");
        ensure!(
            mode != Mode::Mirror || display.mirror,
            "La pantalla no anuncia duplicación compatible."
        );
        ensure!(
            mode != Mode::Audio || display.standalone_audio(false),
            "La pantalla no anuncia audio compatible."
        );
        let path = pairing::path(&display.id)?;
        self.progress("Conectando…");
        let channel = pairing::authorized(display, &path, mode == Mode::Pair, || {
            self.progress("Esperando autorización…");
            let reply = dialogs::ask(
                if display.password {
                    dialogs::Ask::Password
                } else {
                    dialogs::Ask::Pin
                },
                &display.name,
                &self.cancel,
            );
            self.progress("Verificando enlace…");
            reply
        })?;
        let Some(channel) = channel else {
            return Ok("");
        };
        if path.is_file() {
            self.change(|v| {
                for d in &mut v.devices {
                    if d.id == display.id {
                        d.paired = true;
                    }
                }
            });
        }
        if self.cancelled() {
            return Ok("");
        }
        if mode == Mode::Pair {
            return Ok("Pantalla enlazada.");
        }
        if mode == Mode::Audio {
            let mut session = output::AudioOnly::connect(display.endpoint, channel)?;
            if self.cancelled() {
                return Ok("");
            }
            let mut source = output::Output::open()?;
            let mut started = false;
            while !self.cancelled() {
                if let Some((_, block)) = source.next()? {
                    session.push(&block)?;
                    if !started && !self.cancelled() {
                        self.change(|v| {
                            v.audio_ready = true;
                            v.status = "Volumen en la TV".into();
                        });
                        started = true;
                    }
                } else {
                    thread::sleep(Duration::from_millis(4));
                }
            }
            return Ok("Audio detenido.");
        }
        let reconnect = || {
            pairing::authorized(display, &path, false, || Ok(None))?
                .context("Vuelve a enlazar la pantalla.")
        };
        match input {
            Some(source) => playback::cast(self, display, channel, source, reconnect)?,
            None => {
                // Do not keep a control connection idle during browser consent.
                drop(channel);
                share::run(self, reconnect, display.endpoint)?;
            }
        }
        Ok("Transmisión finalizada.")
    }
}

#[cfg(windows)]
fn open_share_page(url: String) -> Result<std::sync::mpsc::Receiver<bool>> {
    use windows_sys::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::w,
    };
    ensure!(
        url.starts_with("http://127.0.0.1:"),
        "Página de captura no válida."
    );
    let link: Vec<_> = url.encode_utf16().chain([0]).collect();
    // SAFETY: link remains a null-terminated UTF-16 string for this call.
    let status = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            w!("open"),
            link.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(status as isize > 32, "No se pudo abrir el navegador.");
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = tx.send(true);
    Ok(rx)
}
#[cfg(target_os = "linux")]
fn open_share_page(url: String) -> Result<std::sync::mpsc::Receiver<bool>> {
    use std::process::{Command, Stdio};
    ensure!(
        url.starts_with("http://127.0.0.1:"),
        "Página de captura no válida."
    );
    let mut child = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Instala xdg-utils para abrir el navegador.")?;
    // Some desktop openers stay attached until the entire browser exits.
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait().is_ok_and(|s| s.success()));
    });
    Ok(rx)
}

// Commands are also useful on Linux desktops without a notification area.
pub fn command(args: &[String]) -> Result<()> {
    let (devices, _) = discover()?;
    if args[0] == "video-list" {
        println!("{}", serde_json::to_string_pretty(&devices)?);
        return Ok(());
    }
    let name = args.get(1).context("Indica la pantalla de destino.")?;
    let device = devices
        .iter()
        .find(|d| &d.name == name && !d.restricted)
        .context("Pantalla no disponible.")?;
    if args[0] == "sync" {
        ensure!(args.len() <= 3, "Usa sync \"Pantalla\" [auto|0..250].");
        return calibration::configure(device, args.get(2).map(String::as_str));
    }
    let mut ctl = Controller::new(|v| eprintln!("{}", v.status));
    if args[0] == "cast" && args.len() > 3 {
        ensure!(
            args.len() == 5 && args[3] == "--audio-advance-ms",
            "Usa --audio-advance-ms seguido de 0 a 250."
        );
        ctl.trial_advance = Some(calibration::parse(&args[4])?);
    }
    let (mode, input) = match args[0].as_str() {
        "pair" => (Mode::Pair, None),
        "mirror" => (Mode::Mirror, None),
        _ => {
            let src = args.get(2).context("Indica un archivo o una URL.")?;
            let path = PathBuf::from(src);
            if path.is_file() {
                (Mode::File, Some(file_input(&path)?))
            } else {
                (Mode::Url, Some(url_input(src)?))
            }
        }
    };
    println!("{}", ctl.run(device, mode, input)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_sources_are_only_direct_http_requests() {
        for url in [
            "file:///tmp/movie",
            "pipe:0",
            "ftp://server",
            "",
            "-f lavfi",
            "https://x:y@host/file",
            "https://example.org/movie\nfoo",
        ] {
            assert!(url_input(url).is_err());
        }
        for url in [
            "http://192.168.1.2:9090/movie.mp4",
            "https://example.org/stream.m3u8?t=2",
        ] {
            assert!(matches!(url_input(url), Ok(Input::Url(_))));
        }
        assert!(file_input(Path::new(".")).is_err());
    }

    fn device(name: &str) -> Display {
        Display {
            name: name.into(),
            endpoint: "192.0.2.5:7000".parse().unwrap(),
            id: name.to_owned(),
            password: false,
            direct: true,
            modern: true,
            mirror: true,
            audio: true,
            model: "TV".into(),
            paired: false,
            pin: false,
            restricted: false,
        }
    }
    #[test]
    fn combines_capabilities_by_identity_and_keeps_audio_choices() {
        let mut d = device("Sala");
        d.id = "hap-001122334455".into();
        assert!(d.needs_pairing());
        d.paired = true;
        assert!(!d.needs_pairing());
        let view = View {
            devices: vec![d],
            ..Default::default()
        };
        let mut speaker = crate::device::Device {
            title: "Sala".into(),
            air: true,
            mac: "55:44:33:22:11:00".into(),
            ..Default::default()
        };
        assert_eq!(view.destinations(&[speaker.clone()]).len(), 2);
        assert!(view.adjustable(&speaker));
        speaker.mac = "00:11:22:33:44:55".into();
        assert!(!view.adjustable(&speaker));
        speaker.hardware = true;
        assert!(view.adjustable(&speaker));
        speaker.hardware = false;
        speaker.server_volume = true;
        assert!(view.adjustable(&speaker));
        let speakers = [speaker];
        let rows = view.destinations(&speakers);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].display.is_some() && rows[0].speaker.is_some());
        let menu = view.menu(&speakers);
        assert_eq!(menu.len(), 1);
        assert!(matches!(menu[0].actions[0].1, Choice::Audio(_)));
        assert!(menu[0].actions.iter().any(|(_,action)| matches!(action,Choice::Video(Request::Start(target,Mode::File)) if target=="hap-001122334455")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn paired_tv_offers_audio_even_without_a_raop_sink() {
        let record =
            discovery::Receiver::parse("TV", "192.168.1.4:7000".parse().unwrap(), false, |key| {
                match key {
                    "features" => Some("0x7F8AD0,0x38BCB46".into()),
                    "flags" => Some("0x244".into()),
                    _ => None,
                }
            })
            .unwrap();
        let mut display = include_display(record).unwrap();
        display.paired = true;
        assert!(display.standalone_audio(false));
        assert!(!display.standalone_audio(true));
        let mut view = View {
            devices: vec![display.clone()],
            ..Default::default()
        };
        let menu = view.menu(&[]);
        assert!(matches!(
            menu[0].actions[0],
            ("Solo audio", Choice::Video(Request::Start(_, Mode::Audio)))
        ));
        view.selected = Some(display.id.clone());
        view.active = true;
        view.audio_only = true;
        assert!(matches!(
            view.menu(&[])[0].actions[0],
            ("Detener audio", Choice::Video(Request::Stop))
        ));
        display.audio = false;
        assert!(!display.standalone_audio(false));
        display.audio = true;
        display.restricted = true;
        assert!(display.actions(false).is_empty());
    }

    #[test]
    fn selection_tracks_refresh_and_respects_restricted_displays() {
        let mut view = View::default();
        view.replace(vec![device("Sala")]);
        assert!(view.selected.is_none());
        view.selected = Some("Sala".into());
        view.replace(vec![device("TV"), device("Sala")]);
        assert_eq!(view.selected.as_deref(), Some("Sala"));
        let mut updated = device("Sala");
        updated.name = "Salón".into();
        view.replace(vec![updated]);
        assert_eq!(view.selected().unwrap().name, "Salón");
        let mut locked = device("TV");
        locked.restricted = true;
        view.replace(vec![locked]);
        assert!(view.selected().is_none());
        let controller = Controller::new(|_| {});
        *controller.view.lock().unwrap() = view;
        controller.request(Request::Select("TV".into()));
        controller.request(Request::Start("TV".into(), Mode::Mirror));
        assert!(!controller.view.lock().unwrap().active);
    }

    #[test]
    #[ignore = "uses the local media fixture from tests/video.sh"]
    fn local_and_http_h264_and_audio_are_ready_for_airplay() {
        use media::{Frame, Movie};
        let local = std::env::var_os("AIRARCO_VIDEO_FILE").unwrap();
        let url = std::env::var("AIRARCO_VIDEO_URL").unwrap();
        for source in [
            file_input(Path::new(&local)).unwrap(),
            url_input(&url).unwrap(),
        ] {
            let mut movie = Movie::open(source).unwrap();
            let (mut video, mut audio) = (0, 0);
            while let Some((_, frame)) = movie.next().unwrap() {
                match frame {
                    Frame::Video(data) => {
                        assert!(data.starts_with(&[0, 0, 0, 1]));
                        video += 1;
                    }
                    Frame::Audio(samples) => audio += samples.len() / 2,
                }
            }
            assert_eq!(video, 48);
            assert!((86000..92000).contains(&audio), "{audio}");
        }
    }
    #[test]
    fn capture_page_waits_for_explicit_consent() {
        use std::io::{Read, Write};
        let page = share::Page::new().unwrap();
        let url = Url::parse(&page.url()).unwrap();
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        let addr = ("127.0.0.1", url.port().unwrap());
        let mut socket = std::net::TcpStream::connect(addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write!(
            socket,
            "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
            url.path(),
            addr.1
        )
        .unwrap();
        assert!(page.accept().unwrap().is_none());
        let mut text = String::new();
        socket.read_to_string(&mut text).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK"));
        assert!(text.contains("getDisplayMedia") && text.contains("button.onclick"));
        assert!(text.contains("frame-ancestors 'none'"));
        assert!(!text.contains("https://"));
    }
}
