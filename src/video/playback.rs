//! Direct playback delegates decoding to the receiver. A file is exposed
//! over HTTP only while its control connection is alive.
use super::{Controller, Input, http::Relay};
use anyhow::{Context, Result, bail, ensure};
use cidermill_airplay::{ControlChannel, PlaybackState};
use std::{
    net::IpAddr,
    thread,
    time::{Duration, Instant},
};

pub fn play(
    ctl: &Controller,
    mut channel: ControlChannel,
    peer: IpAddr,
    input: Input,
) -> Result<()> {
    let relay;
    let url = match input {
        Input::File(path) => {
            relay = Relay::open(&path, channel.connection().local_ip(), peer)?;
            relay.url.as_str()
        }
        Input::Url(ref url) => url.as_str(),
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
                channel.play_url(url, 0.)?;
                channel.start_playback()?;
                Ok(())
            })
            .context("La pantalla rechazó la reproducción directa. Puede requerir FairPlay.")
            .and_then(|()| monitor(ctl, &mut channel))
    } else {
        channel
            .play_url_v1(url, 0.)
            .context("La pantalla rechazó el vídeo. Comprueba el enlace o enlaza la pantalla.")?;
        monitor(ctl, &mut channel)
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
