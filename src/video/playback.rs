//! Direct playback delegates decoding to the receiver. A file is exposed
//! over HTTP only while its control connection is alive.
use super::{Controller, Display, Input, http::Relay, media::Movie};
use anyhow::{Context, Result, bail, ensure};
use cidermill_airplay::{ControlChannel, PlaybackState};
use std::{
    net::IpAddr,
    thread,
    time::{Duration, Instant},
};

// Retry only a capability refusal on /play, before playback starts. A
// cancellation, authentication error, or dropped session must never replay.
enum Direct {
    Accepted,
    Unsupported,
}

fn unsupported(code: Option<u16>) -> bool {
    matches!(code, Some(404 | 405 | 415 | 501))
}

pub fn cast(
    ctl: &Controller,
    display: &Display,
    channel: ControlChannel,
    source: Input,
    reconnect: impl FnOnce() -> Result<ControlChannel>,
) -> Result<()> {
    let channel = if display.direct {
        match direct(ctl, channel, display.endpoint.ip(), &source)? {
            Direct::Accepted => return Ok(()),
            Direct::Unsupported if ctl.cancelled() => return Ok(()),
            Direct::Unsupported => {
                ensure!(
                    display.modern && display.mirror,
                    "La pantalla no admite la reproducción directa de este vídeo."
                );
                ctl.progress("Probando duplicación…");
                reconnect()?
            }
        }
    } else {
        channel
    };
    if !ctl.cancelled() {
        ctl.progress("Preparando vídeo…");
        let movie = Movie::open(source)?;
        if !ctl.cancelled() {
            let advance = ctl
                .trial_advance
                .or_else(|| super::calibration::saved(&display.id));
            movie.send(ctl, channel, display.endpoint, advance)?;
        }
    }
    Ok(())
}

fn direct(
    ctl: &Controller,
    mut channel: ControlChannel,
    peer: IpAddr,
    input: &Input,
) -> Result<Direct> {
    let relay;
    let url = match input {
        Input::File(path) => {
            relay = Relay::open(path, channel.connection().local_ip(), peer)?;
            relay.url.as_str()
        }
        Input::Url(url) => url.as_str(),
    };
    let modern = channel.is_encrypted();
    let session;
    let _events;
    let result = if modern {
        session = channel
            .start_media_session()
            .context("No se pudo iniciar la sesión de vídeo.")?;
        _events = session.events.map(super::mirror::Events::start);
        super::mirror::start_clock(&session.timing, peer, session.setup.timing_port)
            .and_then(|()| {
                channel.record()?;
                if let Err(error) = channel.play_url(url, 0.) {
                    if unsupported(error.status()) {
                        return Ok(Direct::Unsupported);
                    }
                    return Err(error.into());
                }
                channel.start_playback()?;
                Ok(Direct::Accepted)
            })
            .context("La pantalla rechazó la reproducción directa. Puede requerir FairPlay.")
            .and_then(|state| match state {
                Direct::Unsupported => Ok(Direct::Unsupported),
                Direct::Accepted => monitor(ctl, &mut channel).map(|()| Direct::Accepted),
            })
    } else {
        channel
            .play_url_v1(url, 0.)
            .context("La pantalla rechazó el vídeo. Comprueba el enlace o enlaza la pantalla.")?;
        monitor(ctl, &mut channel).map(|()| Direct::Accepted)
    };
    channel.set_timeout(Duration::from_secs(1));
    if result.is_err() || ctl.cancelled() {
        let _ = channel.stop_playback();
    }
    if modern {
        let _ = channel.teardown();
    }
    result
}

fn monitor(ctl: &Controller, channel: &mut ControlChannel) -> Result<()> {
    let since = Instant::now();
    let mut started = false;
    let mut last = None;
    while !ctl.cancelled() {
        let info = channel
            .playback_info()
            .context("Se perdió la conexión con la pantalla.")?;
        let status = match info.state() {
            PlaybackState::Idle if started => return Ok(()),
            PlaybackState::Idle | PlaybackState::Loading => "Cargando vídeo…",
            PlaybackState::Playing => {
                started = true;
                "Transmitiendo vídeo"
            }
            PlaybackState::Paused => {
                if started
                    && let (Some(p), Some(d)) = (info.position_seconds, info.duration_seconds)
                    && d > 0.
                    && p >= d - 0.1
                {
                    return Ok(());
                }
                "En pausa"
            }
            _ => bail!("Estado de reproducción desconocido."),
        };
        if last != Some(status) {
            ctl.progress(status);
            last = Some(status);
        }
        ensure!(
            started || since.elapsed() < Duration::from_secs(30),
            "No se pudo iniciar el vídeo. Comprueba el formato y la red."
        );
        for _ in 0..10 {
            if ctl.cancelled() {
                break;
            }
            thread::sleep(Duration::from_millis(80));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_unsupported_media_route_allows_retry() {
        for code in [401, 403, 429, 453, 470, 500, 503] {
            assert!(!unsupported(Some(code)));
        }
        assert!(!unsupported(None));
        assert!(unsupported(Some(415)));
    }
}
