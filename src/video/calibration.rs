//! Timing correction for media that AirArco decodes and sends itself.
//! Never alter desktop sharing, standalone audio or receiver-native playback.
use super::{Display, pairing};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_MS: u64 = 250;

pub(super) fn parse(raw: &str) -> Result<Duration> {
    let ms: u64 = raw
        .trim()
        .parse()
        .context("Indica el adelanto del audio en milisegundos.")?;
    ensure!(ms <= MAX_MS, "Usa de 0 a 250 ms.");
    Ok(Duration::from_millis(ms))
}

fn location(id: &str) -> Result<PathBuf> {
    // The pairing filename is a digest of the receiver identity. Do not
    // read pairing material or use a display's untrusted name as a path.
    let identity = pairing::path(id)?;
    Ok(identity
        .parent()
        .and_then(Path::parent)
        .context("No hay carpeta de configuración.")?
        .join("sync")
        .join(
            identity
                .file_name()
                .context("Identidad de pantalla no válida.")?,
        )
        .with_extension("ms"))
}

pub(super) fn saved(id: &str) -> Option<Duration> {
    parse(&fs::read_to_string(location(id).ok()?).ok()?).ok()
}

pub(super) fn configure(d: &Display, value: Option<&str>) -> Result<()> {
    let path = location(&d.id)?;
    if let Some(value) = value {
        if value == "auto" {
            if let Err(e) = fs::remove_file(&path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e.into());
            }
        } else {
            let advance = parse(value)?;
            let dir = path.parent().context("No hay carpeta de configuración.")?;
            fs::create_dir_all(dir)?;
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            writeln!(tmp, "{}", advance.as_millis())?;
            tmp.as_file().sync_all()?;
            tmp.persist(&path)?;
        }
    }
    match saved(&d.id) {
        Some(delta) => println!(
            "{} · Adelanto del audio de vídeo {} ms",
            d.name,
            delta.as_millis()
        ),
        None => println!("{} · Sincronización automática", d.name),
    }
    Ok(())
}

// A receiver can describe different paths for buffered and realtime audio.
// Ignore ambiguous values and never treat network latency as A/V skew.
pub(super) fn reported(body: &[u8]) -> Option<Duration> {
    let info = cidermill_airplay::DeviceInfo::parse(body).ok()?;
    let mut delays = info
        .audio_latencies
        .into_iter()
        .filter(|item| {
            item.audio_type == Some(cidermill_airplay::audio::StreamType::REALTIME_CODE as i64)
        })
        .filter_map(|entry| entry.output_latency);
    let first = delays.next()?;
    if first <= 0 || first >= (MAX_MS * 1000) as i64 || !delays.all(|m| m == first) {
        return None;
    }
    Some(Duration::from_micros(first as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_are_bounded_and_per_receiver() {
        assert_eq!(parse("120\n").unwrap(), Duration::from_millis(120));
        for s in ["-1", "251", "NaN", ""] {
            assert!(parse(s).is_err());
        }
        assert_ne!(location("hap-one").unwrap(), location("hap-two").unwrap());
    }
    #[test]
    fn requires_a_consistent_realtime_hint() {
        let hint = |values: &[(i64, i64)]| {
            let mut d = plist::Dictionary::new();
            let entries = values
                .iter()
                .map(|&(kind, us)| {
                    let mut a = plist::Dictionary::new();
                    a.insert("type".into(), kind.into());
                    a.insert("outputLatencyMicros".into(), us.into());
                    plist::Value::Dictionary(a)
                })
                .collect();
            d.insert("audioLatencies".into(), plist::Value::Array(entries));
            let mut bytes = Vec::new();
            plist::Value::Dictionary(d)
                .to_writer_binary(&mut bytes)
                .unwrap();
            reported(&bytes)
        };
        assert_eq!(
            hint(&[(103, 185000), (96, 84000)]),
            Some(Duration::from_millis(84))
        );
        assert_eq!(hint(&[(96, 70000), (96, 90000)]), None);
        assert_eq!(hint(&[(96, 250000)]), None);
        assert_eq!(hint(&[(103, 120000)]), None);
    }
}
