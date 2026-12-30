use crate::audio::Device;
use crate::platform::{self, AudioServer};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::{env, fs, io::Write, os::unix::fs::DirBuilderExt, path::PathBuf, process::Command};

pub const RAOP: &str = "libpipewire-module-raop-discover";
const DROPIN: &str = "context.modules = [ { name = libpipewire-module-raop-discover flags = [ ifexists nofail ] } ]\n";

pub fn xdg(name: &str, fallback: &str) -> PathBuf {
    env::var_os(name)
        .filter(|x| !x.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").expect("HOME")).join(fallback))
}
/// A minimal X11 session may not export XDG_RUNTIME_DIR.
pub fn runtime_dir() -> Result<PathBuf> {
    let path = env::var_os("XDG_RUNTIME_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| xdg("XDG_CACHE_HOME", ".cache").join("airarco"));
    if !path.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)?;
    }
    Ok(path)
}
pub fn run(app: &str, args: &[&str]) -> Result<String> {
    let out = Command::new("timeout")
        .args(["6s", app])
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .with_context(|| format!("No se pudo ejecutar {app}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        bail!(
            "{app}: {}",
            if msg.is_empty() {
                "no respondió".into()
            } else {
                msg.trim().chars().take(175).collect::<String>()
            }
        )
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
#[derive(Clone, Debug, Serialize, Default, PartialEq)]
pub struct Setup {
    pub server: AudioServer,
    pub hint: String,
    pub loaded: bool,
    pub avahi: bool,
    pub plugin: bool,
    pub startup: bool,
    pub command: String,
    pub firewall: String,
}
fn autostart() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("autostart/airarco.desktop")
}
pub fn startup(enable: bool) -> Result<()> {
    let file = autostart();
    if enable && !file.exists() {
        fs::create_dir_all(file.parent().unwrap())?;
        let exe = env::current_exe()?;
        let path = exe.to_str().context("Ruta no válida")?;
        if path.contains(['\n', '\r', '"', '%', '\x60', '$', '\\']) {
            bail!("Ruta no válida para inicio automático")
        }
        fs::File::create_new(file)?.write_all(format!("[Desktop Entry]\nType=Application\nName=AirArco\nExec=\"{path}\" --tray\nIcon=airarco\nX-AirArco=true\n").as_bytes())?;
    } else if !enable && file.exists() {
        if !fs::read_to_string(&file)?.contains("\nX-AirArco=true\n") {
            bail!("La entrada de inicio es externa")
        }
        fs::remove_file(file)?;
    }
    Ok(())
}
pub fn check(loaded: bool, server: AudioServer) -> Setup {
    let avahi = platform::avahi_active();
    let plugin = loaded || server.module_present();
    let (hint, command) = platform::setup_hint(server, plugin, avahi);
    Setup {
        server,
        loaded,
        avahi,
        plugin,
        hint,
        command,
        startup: autostart().exists(),
        firewall: String::new(),
    }
}
pub fn configure(loaded: bool, server: AudioServer) -> Result<String> {
    if loaded {
        return Ok("La detección de AirPlay ya está activa.".into());
    }
    let s = check(false, server);
    if !s.avahi {
        bail!("Inicia Avahi y vuelve a comprobar la red.")
    }
    if server == AudioServer::PulseAudio || !platform::installed("pw-config") {
        run("pactl", &["load-module", "module-raop-discover"])?;
        return Ok("AirPlay activado para esta sesión.".into());
    }
    let modules = run(
        "pw-config",
        &["-n", "pipewire.conf", "merge", "context.modules"],
    )?;
    let file = xdg("XDG_CONFIG_HOME", ".config").join("pipewire/pipewire.conf.d/85-airarco.conf");
    let mut created = false;
    if !modules.contains(RAOP) {
        fs::create_dir_all(file.parent().unwrap())?;
        let mut f = fs::File::create_new(&file)
            .context("Ya existe una configuración de AirArco. No se modificó.")?;
        f.write_all(DROPIN.as_bytes())?;
        created = true;
    }
    if let Err(e) = run("pactl", &["load-module", "module-raop-discover"]) {
        if created && fs::read_to_string(&file)? == DROPIN {
            fs::remove_file(file)?;
        }
        return Err(e);
    }
    Ok("AirPlay activado sin reiniciar el audio.".into())
}
pub fn firewall(devices: &[Device]) -> String {
    let logs = run(
        "journalctl",
        &[
            "-k",
            "-b",
            "--since=-10min",
            "-n",
            "300",
            "--no-pager",
            "-g",
            "UFW BLOCK",
        ],
    )
    .unwrap_or_default();
    let mut rules = std::collections::BTreeSet::new();
    for line in logs.lines() {
        let fields = line
            .split_whitespace()
            .filter_map(|s| s.split_once('='))
            .collect::<std::collections::HashMap<_, _>>();
        let (Some(&iface), Some(&src), Some(&"UDP"), Some(&("6001" | "6002"))) = (
            fields.get("IN"),
            fields.get("SRC"),
            fields.get("PROTO"),
            fields.get("DPT"),
        ) else {
            continue;
        };
        if iface.is_empty()
            || iface.len() > 15
            || !iface
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            continue;
        }
        if let Ok(ip) = src.parse::<std::net::Ipv4Addr>()
            && ip.is_private()
            && devices.iter().any(|d| d.air && d.ip == Some(ip))
        {
            rules.insert(format!(
                "sudo ufw allow in on {iface} from {ip} to any port 6001:6002 proto udp"
            ));
        }
    }
    rules.into_iter().collect::<Vec<_>>().join("\n")
}

fn preference() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("airarco/group-mode")
}
pub fn native_groups() -> bool {
    !fs::read_to_string(preference()).is_ok_and(|s| s.trim() == "pipewire")
}
pub fn prefer_native(enabled: bool) -> Result<()> {
    let file = preference();
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(&file, if enabled { "auto\n" } else { "pipewire\n" })?;
    Ok(())
}
