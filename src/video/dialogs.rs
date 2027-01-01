//! Ask in a fresh GUI process so closing the popup never cancels a prompt.
//! Neither the question nor its answer goes in command line arguments.
use anyhow::{Result, bail};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq)]
pub(super) enum Ask {
    File,
    Url,
    Pin,
    Password,
}

pub(super) fn ask(kind: Ask, target: &str, stop: &AtomicBool) -> Result<Option<String>> {
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--prompt")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&(kind, target))?)?;
    let out = child.stdout.take().unwrap();
    let read = thread::spawn(move || {
        let mut response = String::new();
        out.take(131072)
            .read_to_string(&mut response)
            .map(|_| response)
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
        thread::sleep(Duration::from_millis(75));
    };
    let value = read
        .join()
        .map_err(|_| anyhow::anyhow!("No se pudo leer la respuesta."))??;
    if !status.success() {
        bail!("No se pudo abrir el diálogo de AirArco.");
    }
    if value.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&value)?))
}
