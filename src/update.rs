//! The agent owns all network activity. Panels only receive display state and
//! can request an action for the exact version that the user saw.
mod package;

#[cfg(target_os = "linux")]
use crate::config;
use anyhow::Result;
#[cfg(windows)]
pub(crate) use package::windows::{apply_update, install_user, installed_path};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

const DAILY: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY: Duration = Duration::from_secs(60 * 60);
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    Current,
    Available(String),
    External(String),
    Installing(String),
    Failed,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct View {
    pub phase: Phase,
    pub automatic: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum Request {
    Check,
    Install(String),
    Automatic(bool),
}

pub enum Report {
    Changed(View),
    Notify(String),
    Ready(package::Staged),
}

impl View {
    pub fn label(&self) -> String {
        match &self.phase {
            Phase::Idle => "Buscar actualizaciones".into(),
            Phase::Checking => "Buscando actualizaciones…".into(),
            Phase::Current => "Al día · Volver a buscar".into(),
            Phase::Available(v) => format!("Actualizar a v{v}"),
            Phase::External(v) => format!("v{v} disponible · Instalación externa"),
            Phase::Installing(v) => format!("Instalando v{v}…"),
            Phase::Failed => "Reintentar búsqueda".into(),
        }
    }

    pub fn action(&self) -> Option<Request> {
        match &self.phase {
            Phase::Available(version) => Some(Request::Install(version.clone())),
            Phase::Installing(_) | Phase::Checking => None,
            _ => Some(Request::Check),
        }
    }
}

#[cfg(windows)]
fn local_app_data() -> Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| anyhow::anyhow!("LOCALAPPDATA no está disponible."))
}

fn disabled_file() -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    let base = config::xdg("XDG_CONFIG_HOME", ".config").join("airarco");
    #[cfg(windows)]
    let base = local_app_data()?.join("AirArco");
    Ok(base.join("updates-disabled"))
}

fn set_automatic(enabled: bool) -> Result<()> {
    let file = disabled_file()?;
    if enabled {
        if file.exists() {
            fs::remove_file(file)?;
        }
    } else {
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, "")?;
    }
    Ok(())
}

fn first_notice(version: &str) -> bool {
    #[cfg(target_os = "linux")]
    let dir = config::xdg("XDG_STATE_HOME", ".local/state").join("airarco");
    #[cfg(windows)]
    let Ok(dir) = local_app_data().map(|path| path.join("AirArco")) else {
        return true;
    };
    let file = dir.join("update-notified");
    if fs::read_to_string(&file).is_ok_and(|s| s == version) {
        return false;
    }
    let _ = fs::create_dir_all(dir).and_then(|_| fs::write(file, version));
    true
}

pub fn check_cli() -> Result<()> {
    println!("AirArco {VERSION}");
    match package::latest()? {
        Some(r) => println!("Disponible v{}", r.version),
        None => println!("Al día"),
    }
    Ok(())
}

pub fn start(send: impl Fn(Report) + Send + 'static) -> Sender<Request> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut view = View {
            automatic: disabled_file().is_ok_and(|path| !path.exists()),
            ..View::default()
        };
        let mut pending: Option<package::Release> = None;
        let mut next = Instant::now() + Duration::from_secs(10);
        send(Report::Changed(view.clone()));
        loop {
            let wait = if view.automatic {
                next.saturating_duration_since(Instant::now())
            } else {
                DAILY
            };
            let manual = match rx.recv_timeout(wait) {
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) if !view.automatic => continue,
                Err(RecvTimeoutError::Timeout) => false,
                Ok(Request::Automatic(on)) => {
                    if let Err(e) = set_automatic(on) {
                        send(Report::Notify(e.to_string()));
                    } else {
                        view.automatic = on;
                        if on {
                            next = Instant::now();
                        }
                        send(Report::Changed(view.clone()));
                    }
                    continue;
                }
                Ok(Request::Install(version)) => {
                    if view.action() != Some(Request::Install(version.clone())) {
                        continue;
                    }
                    let Some(release) = pending.take() else {
                        continue;
                    };
                    view.phase = Phase::Installing(version);
                    send(Report::Changed(view.clone()));
                    match package::prepare(&release) {
                        Ok(stage) => send(Report::Ready(stage)),
                        Err(e) => {
                            eprintln!("AirArco update: {e:#}");
                            view.phase = Phase::Failed;
                            send(Report::Changed(view.clone()));
                            send(Report::Notify("No se pudo verificar o instalar la actualización. Se conserva la versión actual.".into()));
                        }
                    }
                    continue;
                }
                Ok(Request::Check) => true,
            };
            view.phase = Phase::Checking;
            send(Report::Changed(view.clone()));
            let result = package::latest();
            next = Instant::now() + if result.is_err() { RETRY } else { DAILY };
            match result {
                Ok(Some(release)) => {
                    let version = release.version.to_string();
                    let eligible = package::target().is_ok();
                    if first_notice(&version) || manual {
                        let detail = if eligible {
                            "Actualiza desde la bandeja o Ajustes."
                        } else {
                            #[cfg(target_os = "linux")]
                            {
                                "Actualiza con tu gestor de paquetes."
                            }
                            #[cfg(windows)]
                            {
                                "Actualiza desde la página de versiones de AirArco."
                            }
                        };
                        send(Report::Notify(format!(
                            "AirArco v{version} disponible. {detail}"
                        )));
                    }
                    pending = Some(release);
                    view.phase = if eligible {
                        Phase::Available(version)
                    } else {
                        Phase::External(version)
                    };
                }
                Ok(None) => {
                    pending = None;
                    view.phase = Phase::Current;
                    if manual {
                        send(Report::Notify(format!("AirArco v{VERSION} está al día.")));
                    }
                }
                Err(e) => {
                    eprintln!("AirArco update check: {e:#}");
                    view.phase = Phase::Failed;
                    if manual {
                        send(Report::Notify(
                            "No se pudo comprobar la versión en GitHub. Inténtalo más tarde."
                                .into(),
                        ));
                    }
                }
            }
            send(Report::Changed(view.clone()));
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_offer_produces_an_install_request() {
        let mut view = View::default();
        for phase in [
            Phase::Idle,
            Phase::Failed,
            Phase::Current,
            Phase::External("1.0.0".into()),
        ] {
            view.phase = phase;
            assert_eq!(view.action(), Some(Request::Check));
        }
        for phase in [Phase::Checking, Phase::Installing("1.0.0".into())] {
            view.phase = phase;
            assert!(view.action().is_none());
        }
        view.phase = Phase::Available("1.0.0".into());
        assert_eq!(view.action(), Some(Request::Install("1.0.0".into())));
    }
}
