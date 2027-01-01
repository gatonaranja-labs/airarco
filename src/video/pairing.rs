//! Store an identity only after a successful verification on a fresh connection.
use super::Display;
use anyhow::{Context, Result, ensure};
use cidermill_airplay::{
    Auth, ControlChannel, OsRng, Protocol,
    client::PinKind,
    legacy::LegacyCredentials,
    pairing::{
        HapCredentials, PairSetup, PairSetupStep, SetupMode, SetupSecrets, constants::HKP_PIN,
    },
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

pub fn path(id: &str) -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    let dir = crate::config::xdg("XDG_CONFIG_HOME", ".config").join("airarco");
    #[cfg(windows)]
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("Falta LOCALAPPDATA.")?)
        .join("AirArco");
    ensure!(dir.is_absolute(), "Directorio de configuración no válido.");
    Ok(dir
        .join("pairings")
        .join(format!("{:x}", Sha256::digest(id.as_bytes()))))
}

fn save(path: &Path, secret: &str) -> Result<()> {
    let dir = path.parent().context("Directorio no disponible.")?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(secret.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

fn connect(d: &Display) -> Result<ControlChannel> {
    ensure!(!d.restricted, "Esta pantalla solo admite miembros de Casa.");
    ControlChannel::builder(d.endpoint.ip().to_string())
        .port(d.endpoint.port())
        .client_name("AirArco")
        .timeout(Duration::from_secs(10))
        .protocol(if d.modern {
            Protocol::Rtsp
        } else {
            Protocol::Http
        })
        .connect()
        .context("La pantalla no respondió. Revisa la red y activa AirPlay.")
}

fn verify(d: &Display, secret: &str) -> Result<ControlChannel> {
    let mut channel = connect(d)?;
    if d.modern {
        let creds = HapCredentials::parse(secret)?;
        channel.authenticate(Auth::Stored(&creds), &mut OsRng)?;
    } else {
        let creds = LegacyCredentials::parse(secret)?;
        channel.authenticate(Auth::Legacy(&creds), &mut OsRng)?;
    }
    Ok(channel)
}

pub fn authorized(
    d: &Display,
    path: &Path,
    force: bool,
    ask: impl FnOnce() -> Result<Option<String>>,
) -> Result<Option<ControlChannel>> {
    if !force && path.try_exists()? {
        ensure!(
            fs::metadata(path)?.len() <= 4096,
            "Datos de enlace no válidos."
        );
        let stored = fs::read_to_string(path)?;
        return verify(d, &stored)
            .map(Some)
            .context("No se pudo verificar la pantalla. Vuelve a enlazarla.");
    }
    let mut channel = connect(d)?;
    if !force && !d.modern && !d.pin {
        return Ok(Some(channel));
    }
    if !d.password {
        channel
            .show_pin(if d.modern {
                PinKind::Hap
            } else {
                PinKind::Legacy
            })
            .context(
                "La pantalla no admite el enlace por código. Revisa sus permisos de AirPlay.",
            )?;
    }
    let invalid = "La pantalla rechazó el enlace. Revisa el código y los permisos de AirPlay.";
    let secret = if d.modern {
        // Some receivers refresh the displayed PIN when the challenge arrives.
        // Wait for that challenge before showing the local dialog.
        let mut pairing = PairSetup::new(SetupMode::Pin, &mut OsRng);
        let request = pairing.start()?;
        let reply = channel
            .post_tlv("/pair-setup", &request, HKP_PIN)
            .context(invalid)?;
        ensure!(
            matches!(
                pairing.handle(&reply).context(invalid)?,
                PairSetupStep::NeedPin
            ),
            invalid
        );
        let Some(pin) = ask()? else { return Ok(None) };
        let mut step = pairing
            .resume_with_pin(if d.password { pin.as_str() } else { pin.trim() })
            .context(invalid)?;
        loop {
            match step {
                PairSetupStep::Send(request) => {
                    let reply = channel
                        .post_tlv("/pair-setup", &request, HKP_PIN)
                        .context(invalid)?;
                    step = pairing.handle(&reply).context(invalid)?;
                }
                PairSetupStep::Done(SetupSecrets::Paired(creds)) => {
                    break creds.to_storage_string();
                }
                _ => anyhow::bail!(invalid),
            }
        }
    } else {
        let Some(pin) = ask()? else { return Ok(None) };
        channel
            .pair_legacy(LegacyCredentials::generate(&mut OsRng), &pin, &mut OsRng)
            .context(invalid)?
            .to_storage_string()
    };
    drop(channel);
    let verified = verify(d, &secret).context(invalid)?;
    save(path, &secret).context("No se pudo guardar el enlace.")?;
    Ok(Some(verified))
}
