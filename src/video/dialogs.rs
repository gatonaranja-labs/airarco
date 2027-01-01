//! System pickers run off the UI thread. User input is read only from the
//! dialog's pipe, never interpolated into a command or passed as a PIN argument.
use anyhow::{Result, bail};
use std::{
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

#[derive(Clone, Copy)]
pub(super) enum Ask {
    File,
    Url,
    Pin,
    Password,
}

#[cfg(target_os = "linux")]
fn open(kind: Ask) -> Result<Child> {
    for app in ["kdialog", "zenity"] {
        let args: &[&str] = match (app, kind) {
            ("kdialog", Ask::File) => &[
                "--getopenfilename",
                ".",
                "*.mp4 *.m4v *.mov *.mkv *.webm *.avi *.ts *.m3u8|Vídeo\n*|Todos",
            ],
            ("kdialog", Ask::Url) => &["--inputbox", "Enlace directo de vídeo (HTTP o HTTPS)"],
            ("kdialog", Ask::Pin) => &["--password", "Escribe el código AirPlay de la pantalla"],
            ("kdialog", Ask::Password) => &["--password", "Contraseña AirPlay de la pantalla"],
            (_, Ask::File) => &["--file-selection"],
            (_, Ask::Url) => &["--entry", "--text=Enlace directo de vídeo (HTTP o HTTPS)"],
            (_, Ask::Pin) => &[
                "--entry",
                "--hide-text",
                "--text=Escribe el código AirPlay de la pantalla",
            ],
            (_, Ask::Password) => &[
                "--entry",
                "--hide-text",
                "--text=Contraseña AirPlay de la pantalla",
            ],
        };
        if let Ok(child) = Command::new(app)
            .args(["--title", "AirArco"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            return Ok(child);
        }
    }
    bail!("Instala KDialog o Zenity para abrir el selector.")
}

#[cfg(windows)]
fn open(kind: Ask) -> Result<Child> {
    use std::os::windows::process::CommandExt;
    let script = include_str!("dialogs.ps1");
    let mode = match kind {
        Ask::File => "file",
        Ask::Url => "url",
        Ask::Pin => "pin",
        Ask::Password => "password",
    };
    // Only ASCII constants enter the command. Limit lookup to the system binary.
    let system =
        std::env::var_os("SystemRoot").ok_or_else(|| anyhow::anyhow!("Falta SystemRoot."))?;
    let exe =
        std::path::PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    Ok(Command::new(exe)
        .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
        .env("AIRARCO_DIALOG", mode)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?)
}

pub(super) fn ask(kind: Ask, stop: &AtomicBool) -> Result<Option<String>> {
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    let mut child = open(kind)?;
    // Drain even very long URLs while the dialog exits.
    let mut out = child.stdout.take().unwrap();
    let read = thread::spawn(move || {
        use std::io::Read;
        let mut s = String::new();
        out.read_to_string(&mut s).map(|_| s)
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if stop.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(100));
    };
    let value = read
        .join()
        .map_err(|_| anyhow::anyhow!("No se pudo leer la respuesta."))??;
    if !status.success() {
        if status.code() == Some(1) {
            return Ok(None);
        }
        bail!("No se pudo abrir el diálogo de AirArco.");
    }
    let value = value.trim_end_matches(['\n', '\r']);
    Ok((!value.is_empty()).then(|| value.to_owned()))
}
