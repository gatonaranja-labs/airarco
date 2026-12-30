//! Desktop and audio capabilities. No desktop environment or init system is required.
use crate::config::{RAOP, run};
use serde::Serialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub enum AudioServer {
    #[default]
    PipeWire,
    PulseAudio,
}
impl AudioServer {
    pub fn detect() -> Self {
        Self::from_info(&run("pactl", &["info"]).unwrap_or_default())
    }
    fn from_info(info: &str) -> Self {
        let name = info
            .lines()
            .find_map(|line| line.strip_prefix("Server Name:"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name.contains("pulseaudio") && !name.contains("pipewire") {
            Self::PulseAudio
        } else {
            Self::PipeWire
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::PipeWire => "PipeWire",
            Self::PulseAudio => "PulseAudio",
        }
    }
    pub fn module_present(self) -> bool {
        let mut dirs = vec![];
        for var in [
            "PIPEWIRE_MODULE_DIR",
            "PULSE_MODULE_PATH",
            "LD_LIBRARY_PATH",
        ] {
            if let Some(value) = env::var_os(var) {
                dirs.extend(env::split_paths(&value).filter(|p| p.is_absolute()));
            }
        }
        for root in [
            "/usr/lib",
            "/usr/lib64",
            "/usr/local/lib",
            "/run/current-system/sw/lib",
        ] {
            dirs.push(PathBuf::from(root));
            if let Ok(entries) = fs::read_dir(root) {
                dirs.extend(
                    entries
                        .flatten()
                        .filter(|p| {
                            let name = p.file_name();
                            let n = name.to_string_lossy();
                            n.contains("-linux-") || n.starts_with("pulse-")
                        })
                        .map(|p| p.path()),
                );
            }
        }
        dirs.iter().any(|dir| match self {
            Self::PipeWire => ["", "pipewire-0.3"]
                .iter()
                .any(|sub| dir.join(sub).join(format!("{RAOP}.so")).is_file()),
            Self::PulseAudio => ["", "modules", "pulseaudio/modules"].iter().any(|sub| {
                let base = dir.join(sub);
                base.join("module-raop-discover.so").is_file()
                    && base.join("module-raop-sink.so").is_file()
            }),
        })
    }
}

pub fn installed(program: &str) -> bool {
    env::var_os("PATH")
        .is_some_and(|paths| env::split_paths(&paths).any(|p| p.join(program).is_file()))
}

pub fn avahi_active() -> bool {
    // Ask the running daemon, including on OpenRC/runit machines. Some distros
    // put avahi-daemon in sbin and hide its PID file from regular users.
    run("avahi-daemon", &["--check"]).is_ok()
        || run(
            "gdbus",
            &[
                "call",
                "--system",
                "--dest",
                "org.freedesktop.DBus",
                "--object-path",
                "/org/freedesktop/DBus",
                "--method",
                "org.freedesktop.DBus.NameHasOwner",
                "org.freedesktop.Avahi",
            ],
        )
        .is_ok_and(|result| result.contains("true"))
        || (Path::new("/run/systemd/system").is_dir()
            && run("systemctl", &["is-active", "avahi-daemon"]).is_ok())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Arch,
    Debian,
    Fedora,
    Other,
}
impl Family {
    fn parse(os: &str) -> Self {
        for key in ["ID=", "ID_LIKE="] {
            let value = os
                .lines()
                .find_map(|l| l.strip_prefix(key))
                .unwrap_or_default();
            for word in value.trim_matches(['"', '\'']).split_whitespace() {
                match word {
                    "arch" | "archlinux" | "cachyos" | "manjaro" | "endeavouros" => {
                        return Self::Arch;
                    }
                    "debian" | "ubuntu" | "linuxmint" | "pop" => return Self::Debian,
                    "fedora" | "nobara" => return Self::Fedora,
                    _ => {}
                }
            }
        }
        Self::Other
    }
    fn packages(self, server: AudioServer) -> Option<(&'static str, &'static str)> {
        use AudioServer::*;
        match (self, server) {
            (Self::Arch, PipeWire) => Some((
                "pacman",
                "sudo pacman -S --needed pipewire-zeroconf pipewire-pulse libpulse avahi",
            )),
            (Self::Arch, PulseAudio) => Some((
                "pacman",
                "sudo pacman -S --needed pulseaudio-zeroconf pulseaudio-rtp libpulse avahi",
            )),
            (Self::Debian, PipeWire) => Some((
                "apt-get",
                "sudo apt-get install pipewire-pulse pipewire-bin libpipewire-0.3-modules pulseaudio-utils avahi-daemon",
            )),
            (Self::Debian, PulseAudio) => Some((
                "apt-get",
                "sudo apt-get install pulseaudio-module-raop pulseaudio-module-zeroconf pulseaudio-utils avahi-daemon",
            )),
            (Self::Fedora, PipeWire) => Some((
                "dnf",
                "sudo dnf install pipewire-pulseaudio pipewire-utils pipewire-libs pulseaudio-utils avahi",
            )),
            (Self::Fedora, PulseAudio) => Some((
                "dnf",
                "sudo dnf install pulseaudio-module-zeroconf pulseaudio-utils avahi",
            )),
            _ => None,
        }
    }
}
pub fn setup_hint(server: AudioServer, plugin: bool, avahi: bool) -> (String, String) {
    let mut steps = vec![];
    let mut commands = vec![];
    if !plugin || !installed("pactl") || (server == AudioServer::PipeWire && !installed("pw-dump"))
    {
        let release = fs::read_to_string("/etc/os-release")
            .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        if let Some((tool, cmd)) = Family::parse(&release).packages(server)
            && installed(tool)
        {
            commands.push(cmd);
        }
        steps.push(format!(
            "Instala pactl y los módulos RAOP de {}.",
            server.label()
        ));
    }
    if !avahi {
        steps.push("Inicia Avahi para buscar dispositivos en la red.".into());
        if Path::new("/run/systemd/system").is_dir() && installed("systemctl") {
            commands.push("sudo systemctl enable --now avahi-daemon.service");
        } else if installed("rc-service") && Path::new("/etc/init.d/avahi-daemon").is_file() {
            commands.push("sudo rc-service avahi-daemon start");
        }
    }
    (steps.join(" "), commands.join(" && "))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identify_server() {
        assert_eq!(
            AudioServer::from_info("Server Name: PulseAudio (on PipeWire 1.4.1)"),
            AudioServer::PipeWire
        );
        assert_eq!(
            AudioServer::from_info("Server Name: pulseaudio"),
            AudioServer::PulseAudio
        );
    }
    #[test]
    fn identify_os() {
        assert_eq!(Family::parse("ID=cachyos\nID_LIKE=arch"), Family::Arch);
        assert_eq!(
            Family::parse("ID=other\nID_LIKE=\"ubuntu debian\""),
            Family::Debian
        );
        assert_eq!(Family::parse("ID=fedora"), Family::Fedora);
        assert!(
            Family::parse("ID=custom")
                .packages(AudioServer::PipeWire)
                .is_none()
        );
        for family in [Family::Arch, Family::Debian, Family::Fedora] {
            assert!(
                !family
                    .packages(AudioServer::PulseAudio)
                    .unwrap()
                    .1
                    .contains("pipewire-pulse")
            );
        }
    }
}
