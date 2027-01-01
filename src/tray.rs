use crate::{
    audio::{self, Action, Status},
    brand::PanelTone,
    config, sonos,
    update::{self, Report, Request, View},
    video,
};
use anyhow::Result;
use ksni::{MenuItem, blocking::TrayMethods, menu::StandardItem};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixDatagram,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Sender},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Launch {
    Background,
    Open,
    Toggle,
    Quit,
}

#[derive(Default)]
struct PanelRequest {
    token: Option<String>,
    click: Option<(i32, i32)>,
    dismiss_on_blur: bool,
}
enum Event {
    Open(PanelRequest),
    Act(Action),
    Update(Request),
    Video(video::Request),
    VideoState(video::View),
    Progress(Report),
    Changed,
    Quit,
}
struct Tray {
    tx: Sender<Event>,
    status: Status,
    tone: PanelTone,
    updates: View,
    video: video::View,
}
impl Tray {
    fn action(label: String, action: Action) -> MenuItem<Self> {
        StandardItem {
            label,
            activate: Box::new(move |this: &mut Self| {
                let _ = this.tx.send(Event::Act(action.clone()));
            }),
            ..Default::default()
        }
        .into()
    }
    fn open(&self, click: Option<(i32, i32)>) {
        let _ = self.tx.send(Event::Open(PanelRequest {
            token: ksni::current_xdg_activation_token(),
            click: click.filter(|&pos| pos != (0, 0) && pos != (-1, -1)),
            dismiss_on_blur: click.is_some(),
        }));
    }
}
impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "airarco".into()
    }
    fn title(&self) -> String {
        "AirArco".into()
    }
    fn icon_name(&self) -> String {
        self.tone.icon_name()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.tone.pixmaps()
    }
    fn activate(&mut self, x: i32, y: i32) {
        self.open(Some((x, y)))
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "AirArco".into(),
            description: self
                .video
                .selected()
                .filter(|_| self.video.audio_only)
                .map_or_else(|| self.status.title(), |display| display.name.clone())
                .replace('&', "&amp;")
                .replace('<', "&lt;"),
            ..Default::default()
        }
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items = vec![
            StandardItem {
                label: "Abrir AirArco".into(),
                activate: Box::new(|t: &mut Self| t.open(None)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];
        for device in self.video.menu(&self.status.devices) {
            let label = device.label.replace('_', "__");
            let mut entries = Vec::new();
            for (name, action) in device.actions {
                let title = if device.screen {
                    name.to_owned()
                } else {
                    label.clone()
                };
                entries.push(match action {
                    video::Choice::Audio(id) => Self::action(title, Action::Route(vec![id], true)),
                    video::Choice::Group(ids) => {
                        Self::action(title, Action::Route(ids, config::native_groups()))
                    }
                    video::Choice::Video(request) => StandardItem {
                        label: title,
                        activate: Box::new(move |t: &mut Self| {
                            let _ = t.tx.send(Event::Video(request.clone()));
                        }),
                        ..Default::default()
                    }
                    .into(),
                });
            }
            if device.screen {
                items.push(
                    ksni::menu::SubMenu {
                        label,
                        enabled: !entries.is_empty(),
                        icon_name: "video-display".into(),
                        submenu: entries,
                        ..Default::default()
                    }
                    .into(),
                );
            } else {
                items.extend(entries);
            }
        }
        if self.status.managed {
            items.push(Self::action("Separar grupo".into(), Action::Release));
        } else if self.status.mixed
            && let Some(output) = self
                .status
                .devices
                .iter()
                .find(|d| !d.air)
                .or_else(|| self.status.devices.iter().find(|d| d.active))
        {
            items.push(Self::action(
                "Detener multiroom".into(),
                Action::Route(vec![output.id.clone()], false),
            ));
        }
        items.push(MenuItem::Separator);
        if self.video.active {
            items.push(
                StandardItem {
                    label: self.video.stop_label().into(),
                    activate: Box::new(|t: &mut Self| {
                        let _ = t.tx.send(Event::Video(video::Request::Stop));
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(Self::action("Buscar dispositivos".into(), Action::Refresh));
        let action = self.updates.action();
        items.push(
            StandardItem {
                label: self.updates.label(),
                enabled: action.is_some(),
                icon_name: "software-update-available".into(),
                activate: Box::new(move |t: &mut Self| {
                    if let Some(request) = &action {
                        let _ = t.tx.send(Event::Update(request.clone()));
                    }
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Salir de AirArco".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.tx.send(Event::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}
pub fn update_request(request: &Request) -> Result<()> {
    let path = config::runtime_dir()?.join("airarco.sock");
    let msg = format!("update\n{}", serde_json::to_string(request)?);
    UnixDatagram::unbound()?.send_to(msg.as_bytes(), path)?;
    Ok(())
}

pub fn video_request(request: video::Request) {
    if let Ok(dir) = config::runtime_dir()
        && let Ok(socket) = UnixDatagram::unbound()
        && let Ok(msg) = serde_json::to_string(&request)
    {
        let _ = socket.send_to(format!("video\n{msg}").as_bytes(), dir.join("airarco.sock"));
    }
}
fn panel_status(panel: &mut Option<Child>, updates: &View, video: &video::View) {
    if let Some(stdin) = panel.as_mut().and_then(|p| p.stdin.as_mut())
        && let Ok(msg) = serde_json::to_string(&(updates, video))
    {
        let _ = writeln!(stdin, "{msg}");
    }
}

fn toggle(
    panel: &mut Option<Child>,
    updates: &View,
    video: &video::View,
    request: PanelRequest,
) -> Result<()> {
    if let Some(child) = panel
        && child.try_wait()?.is_none()
    {
        if let Some(stdin) = child.stdin.as_mut() {
            let _ = stdin.write_all(b"x\n");
        }
        return Ok(());
    }
    let mut cmd = Command::new(env::current_exe()?);
    cmd.env_remove("XDG_ACTIVATION_TOKEN");
    if request.dismiss_on_blur {
        cmd.env("AIRARCO_POPUP", "1");
    }
    if let Some(token) = request.token {
        cmd.env("XDG_ACTIVATION_TOKEN", token);
    }
    cmd.arg("--panel");
    if let Some((x, y)) = request.click {
        cmd.args([x.to_string(), y.to_string()]);
    }
    *panel = Some(
        cmd.stdin(Stdio::piped())
            .env("AIRARCO_PARENT", "1")
            .spawn()?,
    );
    panel_status(panel, updates, video);
    Ok(())
}
fn notify(message: &str) {
    eprintln!("AirArco: {message}");
    // A stalled notification daemon must not block tray or audio commands.
    let message = message.to_owned();
    thread::spawn(move || {
        let _ = Command::new("timeout")
            .args(["5s", "notify-send", "-a", "AirArco", "AirArco", &message])
            .status();
    });
}
fn watch(tx: Sender<Event>) -> Result<Child> {
    let mut sub = Command::new("pactl")
        .arg("subscribe")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = sub.stdout.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if (line.contains(" on sink ") || line.contains(" on server "))
                && tx.send(Event::Changed).is_err()
            {
                break;
            }
        }
    });
    Ok(sub)
}
pub fn run(launch: Launch) -> Result<()> {
    let path = config::runtime_dir()?.join("airarco.sock");
    let lock = fs::File::create(path.with_extension("lock"))?;
    let token = env::var("XDG_ACTIVATION_TOKEN").ok();
    match lock.try_lock() {
        Ok(()) if launch == Launch::Quit => return Ok(()),
        Ok(()) => (),
        Err(fs::TryLockError::Error(e)) => return Err(e.into()),
        Err(fs::TryLockError::WouldBlock) => {
            let action = match launch {
                Launch::Background => return Ok(()),
                Launch::Open => "open",
                Launch::Toggle => "toggle",
                Launch::Quit => "quit",
            };
            let msg = format!("{action}\n{}", token.unwrap_or_default());
            UnixDatagram::unbound()?.send_to(msg.as_bytes(), &path)?;
            return Ok(());
        }
    }
    if path.exists() {
        fs::remove_file(&path)?;
    }
    let socket = UnixDatagram::bind(&path)?;
    let (tx, rx) = mpsc::channel();
    let progress = tx.clone();
    let worker = update::start(move |report| {
        let _ = progress.send(Event::Progress(report));
    });
    let mut updates = View::default();
    let video_tx = tx.clone();
    let sender = video::Controller::new(move |state| {
        let _ = video_tx.send(Event::VideoState(state));
    });
    let mut video = video::View::default();
    let ipc = tx.clone();
    thread::spawn(move || {
        let mut bytes = [0; 4096];
        while let Ok(count) = socket.recv(&mut bytes) {
            let Ok(msg) = std::str::from_utf8(&bytes[..count]) else {
                continue;
            };
            let (action, token) = msg.split_once('\n').unwrap_or((msg, ""));
            let event = match action {
                "quit" => Event::Quit,
                "video" => match serde_json::from_str(token) {
                    Ok(request) => Event::Video(request),
                    Err(_) => continue,
                },
                "update" => match serde_json::from_str(token) {
                    Ok(request) => Event::Update(request),
                    Err(_) => continue,
                },
                "open" | "toggle" => Event::Open(PanelRequest {
                    token: (!token.is_empty() && !token.contains('\0')).then(|| token.to_owned()),
                    dismiss_on_blur: action == "toggle",
                    click: None,
                }),
                _ => continue,
            };
            if ipc.send(event).is_err() {
                break;
            }
        }
    });
    let mut panel = None;
    if launch != Launch::Background {
        toggle(
            &mut panel,
            &updates,
            &video,
            PanelRequest {
                token,
                dismiss_on_blur: launch == Launch::Toggle,
                click: None,
            },
        )?;
    }
    // The session bus and its StatusNotifierWatcher are optional. Keep the
    // launcher, shortcut and audio agent working on desktops without a tray.
    let handle = Tray {
        tx: tx.clone(),
        status: Status::default(),
        tone: PanelTone::detect(),
        updates: updates.clone(),
        video: video::View::default(),
    }
    .assume_sni_available(true)
    .spawn()
    .inspect_err(|e| eprintln!("AirArco: bandeja no disponible ({e})"))
    .ok();
    // Autostart may precede Avahi or the audio server. Try once when
    // both become ready, and rearm after the audio server disconnects.
    if env::var("AIRARCO_UPDATED").as_deref() == Ok(update::VERSION) {
        notify(&format!("AirArco se actualizó a v{}.", update::VERSION));
    }
    let mut discovery_pending = true;
    let mut sub = watch(tx.clone()).ok();
    let mut running = String::new();
    let mut retry = vec![];
    let mut refresh = Instant::now();
    let mut screens = refresh;
    let mut prev = Status::default();
    loop {
        let now = Instant::now();
        if now >= screens {
            sender.request(video::Request::Scan);
            screens = now + Duration::from_secs(45);
        }
        if retry.first().is_some_and(|t| *t <= now) {
            retry.remove(0);
            if let Err(e) = audio::execute(Action::Reconcile) {
                eprintln!("{e:#}");
            }
            refresh = now;
        }
        if now >= refresh {
            if sub
                .as_mut()
                .is_none_or(|s| s.try_wait().ok().flatten().is_some())
            {
                sub = watch(tx.clone()).ok();
            }
            if let Ok(s) = audio::status(false) {
                if discovery_pending && (s.setup.loaded || (s.setup.avahi && s.setup.plugin)) {
                    discovery_pending = false;
                    if !s.setup.loaded
                        && let Err(e) = audio::execute(Action::Setup)
                    {
                        notify(&e.to_string());
                    }
                }
                let stream = s
                    .devices
                    .iter()
                    .find(|d| d.running && d.id == s.default)
                    .map(|d| d.id.clone())
                    .unwrap_or_default();
                if stream != running {
                    running = stream;
                    retry.clear();
                    if !running.is_empty() && sonos::managed() {
                        retry = vec![
                            now + Duration::from_millis(600),
                            now + Duration::from_millis(2000),
                        ];
                    }
                }
                if s != prev {
                    if let Some(handle) = &handle {
                        handle.update(|t| t.status = s.clone());
                    }
                    prev = s;
                }
            } else {
                discovery_pending = true;
            }
            refresh = Instant::now() + Duration::from_secs(if sonos::managed() { 6 } else { 25 });
        }
        if let Some(child) = &mut panel
            && child.try_wait()?.is_some()
        {
            panel = None;
        }
        let wake = retry
            .first()
            .copied()
            .unwrap_or(refresh)
            .min(refresh)
            .min(screens);
        let interval = wake.saturating_duration_since(Instant::now());
        // Reap a closed panel promptly even when no audio device changed.
        let wait = if panel.is_some() {
            interval.min(Duration::from_millis(350))
        } else {
            interval
        };
        match rx.recv_timeout(wait) {
            Ok(Event::Open(request)) => {
                if panel.is_none() {
                    sender.request(video::Request::Scan);
                }
                toggle(&mut panel, &updates, &video, request)?;
            }
            Ok(Event::Video(request)) => sender.request(request),
            Ok(Event::VideoState(state)) => {
                if (video.active != state.active
                    || video.devices != state.devices
                    || video.groups != state.groups)
                    && let Some(handle) = &handle
                {
                    handle.update(|t| t.video = state.clone());
                }
                if state.warning != video.warning
                    && let Some(message) = &state.warning
                {
                    notify(message);
                }
                video = state;
                panel_status(&mut panel, &updates, &video);
            }
            Ok(Event::Update(request)) => {
                let _ = worker.send(request);
            }
            Ok(Event::Progress(Report::Notify(message))) => notify(&message),
            Ok(Event::Progress(Report::Changed(view))) => {
                updates = view;
                panel_status(&mut panel, &updates, &video);
                if let Some(handle) = &handle {
                    handle.update(|t| t.updates = updates.clone());
                }
            }
            Ok(Event::Progress(Report::Ready(stage))) => {
                // Drain the panel's in-flight audio command before replacing the
                // process. PipeWire/PulseAudio and speaker groups stay running.
                sender.shutdown();
                close_children(&mut panel, &mut sub);
                if let Err(err) = stage.restart() {
                    eprintln!("AirArco update: {err:#}");
                    notify("No se pudo reiniciar AirArco. La versión anterior sigue en ejecución.");
                    let _ = worker.send(Request::Check);
                    refresh = Instant::now();
                }
            }
            Ok(Event::Act(action)) => {
                let action = match action {
                    Action::Refresh => {
                        sender.request(video::Request::Scan);
                        Action::Refresh
                    }
                    Action::Route(ids, _) => {
                        if video.audio_only {
                            sender.request(video::Request::Stop);
                        }
                        Action::Route(ids, config::native_groups())
                    }
                    other => other,
                };
                if let Err(e) = audio::execute(action) {
                    notify(&e.to_string());
                }
                refresh = Instant::now();
            }
            Ok(Event::Quit) => break,
            Ok(Event::Changed) => {
                refresh = refresh.min(Instant::now() + Duration::from_millis(150))
            }
            Err(_) => {}
        }
    }
    sender.shutdown();
    close_children(&mut panel, &mut sub);
    fs::remove_file(path)?;
    Ok(())
}

fn close_children(panel: &mut Option<Child>, sub: &mut Option<Child>) {
    if let Some(mut child) = panel.take() {
        drop(child.stdin.take());
        let _ = child.wait();
    }
    if let Some(mut p) = sub.take() {
        let _ = p.kill();
        let _ = p.wait();
    }
}
