//! User-approved video sessions. The persistent agent owns discovery, pairing
//! and the sender, so dismissing a popup never interrupts playback.
#[cfg(target_os = "linux")]
mod avahi;
mod dialogs;

use anyhow::{Context, Result, bail, ensure};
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
use tvpipe::{Input, Options, Storage};
use url::Url;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Display {
    pub name: String,
    endpoint: String,
    pub model: String,
    pub paired: bool,
    pub pin: bool,
    pub restricted: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum Mode {
    File,
    Url,
    Mirror,
    Pair,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Request {
    Scan,
    Select(String),
    Start(Mode),
    Stop,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct View {
    pub devices: Vec<Display>,
    pub selected: Option<String>,
    pub scanning: bool,
    pub active: bool,
    pub status: String,
    pub warning: Option<String>,
}

fn options() -> Options {
    Options::new().storage(Storage::app("airarco"))
}

fn include_display(d: &tvpipe::Device) -> Option<Display> {
    let service = d.airplay.as_ref()?;
    if !service.mirroring || d.name.is_empty() || d.name.chars().any(char::is_control) {
        return None;
    }
    Some(Display {
        name: d.name.clone(),
        endpoint: service.endpoint.address.clone(),
        model: service.model.clone().unwrap_or_else(|| "AirPlay".into()),
        paired: service.paired.unwrap_or(false),
        pin: service.pin || service.password,
        restricted: service.home_only,
    })
}

pub fn discover() -> Result<Vec<Display>> {
    #[cfg(target_os = "linux")]
    let avahi = thread::spawn(|| crate::config::run("avahi-browse", &["-rtpk", "_airplay._tcp"]));
    let found = tvpipe::discover_with(&options(), Duration::from_secs(3));
    let mut devices: Vec<_> = found
        .as_ref()
        .into_iter()
        .flatten()
        .filter_map(include_display)
        .collect();
    #[cfg(target_os = "linux")]
    if let Ok(Ok(records)) = avahi.join() {
        devices.extend(records.lines().filter_map(avahi::parse));
    }
    if devices.is_empty() && found.is_err() {
        bail!("No se pudo buscar pantallas.")
    }
    devices.sort_by(|a, b| a.name.cmp(&b.name));
    devices.dedup_by(|a, b| a.name == b.name);
    Ok(devices)
}

impl View {
    pub fn selected(&self) -> Option<&Display> {
        self.devices
            .iter()
            .find(|d| Some(&d.name) == self.selected.as_ref())
    }

    fn replace(&mut self, mut devices: Vec<Display>) {
        // Avahi does not report our local pairing store. Preserve verified
        // status while this particular endpoint is still present.
        for device in &mut devices {
            device.paired |= self.devices.iter().any(|old| {
                old.paired && device.name == old.name && device.endpoint == old.endpoint
            });
        }
        self.devices = devices;
        if self.selected().is_none() && !self.active {
            self.selected = match self.devices.as_slice() {
                [only] if !only.restricted => Some(only.name.clone()),
                _ => None,
            };
        }
        self.scanning = false;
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
    Ok(Input::url(url.to_string()))
}

fn file_input(path: &Path) -> Result<Input> {
    ensure!(path.is_file(), "Elige un archivo de vídeo local.");
    Ok(Input::path(
        path.canonicalize()
            .context("No se pudo abrir el archivo.")?,
    ))
}

fn friendly(e: &tvpipe::Error) -> &'static str {
    eprintln!(
        "AirArco video: {:?} ({})",
        e.kind(),
        e.code().unwrap_or("unspecified")
    );
    match e.code() {
        Some("fairplay-required") => "Esta pantalla exige FairPlay. No se admite en esta versión.",
        Some("ffmpeg-missing") => "Instala FFmpeg para abrir este vídeo.",
        Some("pairing-required") => "Enlaza la pantalla y vuelve a intentarlo.",
        Some("pin-missing") => "Enlace cancelado.",
        _ if e.kind() == tvpipe::ErrorKind::Timeout => {
            "La pantalla no respondió. Actívala y comprueba que AirPlay esté disponible."
        }
        _ if e.kind() == tvpipe::ErrorKind::Auth => {
            "La pantalla rechazó el enlace. Revisa el código y los permisos de AirPlay."
        }
        _ => "No se pudo transmitir. Comprueba la pantalla, el formato y FFmpeg.",
    }
}

type Update = dyn Fn(View) + Send + Sync;
#[derive(Clone)]
pub struct Controller {
    view: Arc<Mutex<View>>,
    cancel: Arc<AtomicBool>,
    send: Arc<Update>,
    job: Arc<Mutex<Option<thread::JoinHandle<()>>>>,
}

impl Controller {
    pub fn new(send: impl Fn(View) + Send + Sync + 'static) -> Self {
        Self {
            view: Default::default(),
            cancel: Default::default(),
            send: Arc::new(send),
            job: Default::default(),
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
                        Ok(devices) => v.replace(devices),
                        Err(_) => {
                            v.scanning = false;
                            v.warning = Some("No se pudo buscar pantallas en la red local.".into());
                        }
                    });
                });
            }
            Request::Select(name) => {
                if !v.devices.iter().any(|d| d.name == name && !d.restricted) {
                    return;
                }
                v.selected = Some(name);
                v.warning = None;
                v.status.clear();
            }
            Request::Start(mode) => {
                let Some(display) = v.selected().filter(|d| !d.restricted).cloned() else {
                    return;
                };
                v.active = true;
                v.warning = None;
                v.status = "Preparando…".into();
                self.cancel.store(false, Ordering::Release);
                let me = self.clone();
                *self.job.lock().unwrap() = Some(thread::spawn(move || {
                    let result = me.run(&display, mode, None);
                    me.change(|v| {
                        v.active = false;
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

    fn pin(&self, req: &tvpipe::PinRequest) -> Option<String> {
        self.progress("Esperando autorización…");
        let ask = if req.password {
            dialogs::Ask::Password
        } else {
            dialogs::Ask::Pin
        };
        let result = dialogs::ask(ask, &self.cancel);
        self.progress("Verificando enlace…");
        result.ok().flatten()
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
                let Some(value) = dialogs::ask(ask, &self.cancel)? else {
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
        let me = self.clone();
        let opts = options()
            .to(format!("airplay:{}", display.endpoint))
            .on_pin(move |req| me.pin(req));
        if mode == Mode::Pair {
            self.progress("Enlazando pantalla…");
            tvpipe::pair_with(&display.endpoint, &opts, |req| self.pin(req))
                .map_err(|e| anyhow::anyhow!(friendly(&e)))?;
            self.change(|v| {
                for d in &mut v.devices {
                    if d.name == display.name {
                        d.paired = true;
                    }
                }
            });
            return Ok("Pantalla enlazada.");
        }
        if self.cancelled() {
            return Ok("");
        }
        // A PIN flag is only a hint. Try the saved authorization first.
        // play() handles pairing on demand. share() reports it asynchronously.
        let mut retry = mode == Mode::Mirror;
        let mut input = input;
        let end = loop {
            self.progress("Conectando…");
            let session = match input.take() {
                Some(i) => tvpipe::play(i, opts.clone()),
                None => {
                    self.progress("Elige qué compartir en el navegador.");
                    tvpipe::share(None, opts.clone().open_share_page(cfg!(windows)))
                }
            }
            .map_err(|e| anyhow::anyhow!(friendly(&e)))?;
            #[cfg(target_os = "linux")]
            let opener = if mode == Mode::Mirror && !self.cancelled() {
                session.share_url().map(open_share_page).transpose()?
            } else {
                None
            };
            let mut started = false;
            while !session.wait_timeout(Duration::from_millis(150)) {
                if self.cancelled() {
                    let _ = session.stop();
                    return Ok("");
                }
                #[cfg(target_os = "linux")]
                if !started
                    && opener
                        .as_ref()
                        .is_some_and(|r| matches!(r.try_recv(), Ok(false)))
                {
                    let _ = session.stop();
                    bail!("No se pudo abrir el navegador. Comprueba el navegador predeterminado.");
                }
                if !started && session.started().is_some() {
                    started = true;
                    self.progress(if mode == Mode::Mirror {
                        "Compartiendo pantalla"
                    } else {
                        "Transmitiendo vídeo"
                    });
                }
            }
            match session.wait() {
                Ok(end) => break end,
                Err(e) if retry && e.code() == Some("pairing-required") && !self.cancelled() => {
                    retry = false;
                    self.run(display, Mode::Pair, None)?;
                    if self.cancelled() {
                        return Ok("");
                    }
                }
                Err(e) => bail!(friendly(&e)),
            }
        };
        match end.reason {
            tvpipe::events::EndReason::Error => bail!("No se pudo reproducir el contenido."),
            tvpipe::events::EndReason::ReceiversGone => {
                bail!("Se perdió la conexión con la pantalla.")
            }
            _ => Ok("Transmisión finalizada."),
        }
    }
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
    let devices = discover()?;
    if args[0] == "video-list" {
        println!("{}", serde_json::to_string_pretty(&devices)?);
        return Ok(());
    }
    let name = args.get(1).context("Indica la pantalla de destino.")?;
    let device = devices
        .iter()
        .find(|d| &d.name == name && !d.restricted)
        .context("Pantalla no disponible.")?;
    let ctl = Controller::new(|v| eprintln!("{}", v.status));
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
    use tvpipe::PlayerOptions;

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
            endpoint: "192.0.2.5:7000".into(),
            model: "TV".into(),
            paired: false,
            pin: false,
            restricted: false,
        }
    }
    #[test]
    fn selection_tracks_refresh_and_respects_restricted_displays() {
        let mut view = View::default();
        view.replace(vec![device("Sala")]);
        assert_eq!(view.selected.as_deref(), Some("Sala"));
        view.replace(vec![device("TV"), device("Sala")]);
        assert_eq!(view.selected.as_deref(), Some("Sala"));
        view.devices[1].paired = true;
        view.replace(vec![device("Sala")]);
        assert!(view.devices[0].paired);
        let mut locked = device("TV");
        locked.restricted = true;
        view.replace(vec![locked]);
        assert!(view.selected().is_none());
        let controller = Controller::new(|_| {});
        *controller.view.lock().unwrap() = view;
        controller.request(Request::Select("TV".into()));
        controller.request(Request::Start(Mode::Mirror));
        assert!(!controller.view.lock().unwrap().active);
    }

    fn local_options() -> Options {
        Options::new()
            .storage(Storage::memory())
            .player(PlayerOptions::new().open(false).wait_for_viewer(false))
    }

    #[test]
    #[ignore = "uses only loopback and the silent test fixture generated by tests/video.sh"]
    fn local_and_http_video_reach_a_player() {
        let path = PathBuf::from(std::env::var_os("AIRARCO_VIDEO_FILE").unwrap());
        let direct = std::env::var("AIRARCO_VIDEO_URL").unwrap();
        for source in [file_input(&path).unwrap(), url_input(&direct).unwrap()] {
            let session = tvpipe::preview(Some(source), local_options()).unwrap();
            assert!(session.wait_timeout(Duration::from_secs(15)));
            let end = session.wait().unwrap();
            assert_eq!(end.reason, tvpipe::events::EndReason::Eof);
        }
    }

    #[test]
    #[ignore = "opens a browser capture page on loopback without capturing anything"]
    fn screen_sharing_waits_for_consent() {
        use std::io::{Read, Write};
        let session = tvpipe::share(None, local_options().to("browser")).unwrap();
        let url = Url::parse(&session.share_url().expect("share page")).unwrap();
        assert!(matches!(url.host_str(), Some("127.0.0.1" | "localhost")));
        let mut socket = std::net::TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        write!(
            socket,
            "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            &url[url::Position::BeforePath..url::Position::AfterQuery],
            url.port().unwrap()
        )
        .unwrap();
        let mut buf = [0; 128];
        let n = socket.read(&mut buf).unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).contains("200 OK"));
        assert!(session.started().is_none());
        let _ = session.stop();
    }
}
