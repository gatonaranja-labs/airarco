//! Realtime ALAC negotiation for both desktop audio and screen sessions.
use anyhow::{Context, Result, bail};
use cidermill_airplay::{
    ControlChannel, OsRng, RtpTimestamp,
    audio::{Action, AudioSendConfig, AudioSendState, StreamFormat, StreamType, TimingMode},
};
use std::{
    net::{SocketAddr, UdpSocket},
    time::Instant,
};

pub const FORMAT: StreamFormat = StreamFormat::ALAC_44100_16_STEREO;
pub const VIDEO_LEAD_MS: u32 = 250;
pub const VIDEO_LEAD_FRAMES: u32 = FORMAT.sample_rate * VIDEO_LEAD_MS / 1000;
pub const SAMPLES: usize = FORMAT.frames_per_packet as usize * 2;

pub fn open(
    channel: &mut ControlChannel,
    data: &UdpSocket,
    control_port: u16,
    peer: &mut SocketAddr,
    clock: Instant,
    base: Option<RtpTimestamp>,
) -> Result<AudioSendState> {
    let mut cfg = AudioSendConfig::generate(
        channel.connection(),
        StreamType::Realtime,
        FORMAT,
        control_port,
        TimingMode::Ntp,
        &mut OsRng,
    );
    if let Some(ts) = base {
        cfg = cfg.with_first_timestamp(ts);
    }
    // A screen soundtrack has a shorter playout delay than desktop audio.
    // The ALAC packetizer and negotiated session remain shared.
    let mut screen_setup = None;
    if base.is_none() {
        let mut fields = cfg.stream.stream_dictionary();
        fields.insert("usingScreen".into(), true.into());
        fields.insert("isMedia".into(), false.into());
        fields.insert("latencyMin".into(), i64::from(VIDEO_LEAD_FRAMES).into());
        fields.insert("latencyMax".into(), i64::from(VIDEO_LEAD_FRAMES).into());
        let mut body = plist::Dictionary::new();
        body.insert(
            "streams".into(),
            plist::Value::Array(vec![plist::Value::Dictionary(fields)]),
        );
        let mut bytes = Vec::new();
        plist::Value::Dictionary(body).to_writer_binary(&mut bytes)?;
        screen_setup = Some(bytes);
    }
    let mut state = AudioSendState::new(cfg);
    loop {
        match state.poll(clock.elapsed()) {
            Action::Send { mut request, .. } => {
                if request.method == "SETUP"
                    && let Some(body) = screen_setup.take()
                {
                    request.body = body;
                }
                let method = request.method.clone();
                let reply = channel
                    .session_request(request)
                    .with_context(|| format!("Sin respuesta para {method} de audio."))?;
                state.on_response(&reply)?
            }
            Action::ConnectData {
                data_port,
                control_port,
                ..
            } => {
                peer.set_port(control_port);
                data.connect((peer.ip(), data_port))?;
                state.data_connected();
            }
            Action::StartStreaming { .. } => return Ok(state),
            Action::Failed { reason, .. } => bail!("{reason}"),
            _ => bail!("Respuesta de audio AirPlay inesperada."),
        }
    }
}
