use crate::{
    audio::{self, Action, Status},
    brand::PanelTone,
    config, sonos,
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
    Changed,
    Quit,
}
struct Tray {
    tx: Sender<Event>,
    status: Status,
    tone: PanelTone,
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
                .status
                .title()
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
        for d in &self.status.devices {
            items.push(Self::action(
                format!(
                    "{}{}",
                    if d.active { "✓  " } else { "" },
                    d.title.replace('_', "__")
                ),
                Action::Route(vec![d.id.clone()], true),
            ));
        }
        let air = self.status.air();
        if self.status.managed {
            items.push(Self::action("Separar grupo Sonos".into(), Action::Release));
        } else if air.len() > 1 {
            items.push(Self::action(
                "Reproducir en todos".into(),
                Action::Route(
                    air.iter().map(|d| d.id.clone()).collect(),
                    config::native_groups(),
                ),
            ));
        }
        items.push(MenuItem::Separator);
        items.push(Self::action("Buscar dispositivos".into(), Action::Refresh));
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
fn toggle(panel: &mut Option<Child>, request: PanelRequest) -> Result<()> {
    if let Some(child) = panel
        && child.try_wait()?.is_none()
    {
        if let Some(stdin) = child.stdin.as_mut() {
            let _ = stdin.write_all(b"x");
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
    Ok(())
}
fn notify(message: &str) {
    eprintln!("AirArco: {message}");
    let _ = Command::new("notify-send")
        .args(["-a", "AirArco", "AirArco", message])
        .status();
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
    }
    .assume_sni_available(true)
    .spawn()
    .inspect_err(|e| eprintln!("AirArco: bandeja no disponible ({e})"))
    .ok();
    // Autostart may precede Avahi or the audio server. Try once when
    // both become ready, and rearm after the audio server disconnects.
    let mut discovery_pending = true;
    let mut sub = watch(tx.clone()).ok();
    let mut running = String::new();
    let mut retry = vec![];
    let mut refresh = Instant::now();
    let mut prev = Status::default();
    loop {
        let now = Instant::now();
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
        let wake = retry.first().copied().unwrap_or(refresh).min(refresh);
        let interval = wake.saturating_duration_since(Instant::now());
        // Reap a closed panel promptly even when no audio device changed.
        let wait = if panel.is_some() {
            interval.min(Duration::from_millis(350))
        } else {
            interval
        };
        match rx.recv_timeout(wait) {
            Ok(Event::Open(request)) => toggle(&mut panel, request)?,
            Ok(Event::Act(action)) => {
                let action = match action {
                    Action::Route(ids, _) => Action::Route(ids, config::native_groups()),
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
    if let Some(mut child) = panel {
        drop(child.stdin.take());
        let _ = child.wait();
    }
    if let Some(mut p) = sub {
        let _ = p.kill();
        let _ = p.wait();
    }
    fs::remove_file(path)?;
    Ok(())
}
