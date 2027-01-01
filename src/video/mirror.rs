//! H.264 and stereo ALAC on one authorized AirPlay control connection.
use crate::realtime::{self, FORMAT, SAMPLES, VIDEO_LEAD_FRAMES, VIDEO_LEAD_MS};
use anyhow::{Context, Result, bail, ensure};
use cidermill_airplay::{
    ControlChannel, NtpTimestamp, OsRng,
    audio::{Action, AudioSendState, RealtimeSender},
    mirror::setup::draw_stream_connection_id,
    session::{EventChannel, SetupParams},
    timing::{TimingPacket, TimingServer},
};
use std::{
    net::{SocketAddr, TcpStream, UdpSocket},
    sync::Arc,
    time::{Duration, Instant},
};

struct Sound {
    state: AudioSendState,
    packets: RealtimeSender,
    control: UdpSocket,
    data: UdpSocket,
    partial: Vec<i32>,
    anchor: Option<NtpTimestamp>,
    sent: u64,
}
impl Sound {
    fn open(channel: &mut ControlChannel, mut peer: SocketAddr, clock: Instant) -> Result<Self> {
        let local = channel.connection().local_ip();
        let control = UdpSocket::bind((local, 0))?;
        control.set_nonblocking(true)?;
        let data = UdpSocket::bind((local, 0))?;
        let state = realtime::open(
            channel,
            &data,
            control.local_addr()?.port(),
            &mut peer,
            clock,
            None,
        )?;
        let packets = RealtimeSender::from_state(&state, peer.ip(), clock.elapsed())?
            // Flag 4 uses exactly the negotiated delay. Flag 7 would add
            // another 11,025 samples on some receivers.
            .with_sync_flags(4)
            .with_latency_frames(VIDEO_LEAD_FRAMES);
        Ok(Self {
            state,
            packets,
            control,
            data,
            partial: Vec::with_capacity(SAMPLES),
            anchor: None,
            sent: 0,
        })
    }
    fn send(&mut self, pcm: &[i16], elapsed: Duration, captured: NtpTimestamp) -> Result<()> {
        let origin = *self.anchor.get_or_insert(captured);
        let mut request = [0u8; 128];
        for _ in 0..4 {
            let Ok((n, source)) = self.control.recv_from(&mut request) else {
                break;
            };
            self.packets.receive_control(&request[..n], source);
        }
        for sample in pcm {
            self.partial.push(i32::from(*sample));
            if self.partial.len() == SAMPLES {
                // The sync packet pairs an RTP sample with its media time.
                // Neither mux order nor socket scheduling can shift that pair.
                let capture =
                    origin.wrapping_add_secs_f64(self.sent as f64 / f64::from(FORMAT.sample_rate));
                while let Some(out) = self.packets.poll_transmit(elapsed, capture) {
                    let _ = self.control.send_to(out.data, out.to);
                }
                self.data.send(self.packets.packet(&self.partial)?)?;
                self.sent += u64::from(FORMAT.frames_per_packet);
                self.partial.clear();
            }
        }
        Ok(())
    }
}

// HAP receivers need the stream descriptor, including both fixed-size
// placeholder fields, on the already verified and encrypted control connection. Never put
// the control channel's own keys in a media request.
fn video_endpoint(channel: &mut ControlChannel, id: u64) -> Result<u16> {
    use cidermill_airplay::mirror::{MirrorStreamReply, MirrorStreamSetup};
    use plist::{Dictionary, Value};
    ensure!(
        channel.is_encrypted(),
        "Falta autorización para duplicar la pantalla."
    );
    let mut item = MirrorStreamSetup {
        stream_connection_id: id,
    }
    .to_value();
    let fields = item
        .as_dictionary_mut()
        .context("Descriptor de vídeo no válido.")?;
    fields.insert("latencyMs".into(), i64::from(VIDEO_LEAD_MS).into());
    fields.insert(
        "timestampInfo".into(),
        Value::Array(
            ["SubSu", "BePxT", "AfPxT", "BefEn", "EmEnc"]
                .into_iter()
                .map(|name| {
                    let mut phase = Dictionary::new();
                    phase.insert("name".into(), name.into());
                    Value::Dictionary(phase)
                })
                .collect(),
        ),
    );
    let mut placeholder = vec![0u8; 16];
    getrandom::fill(&mut placeholder)
        .map_err(|_| anyhow::anyhow!("No se pudo iniciar el vídeo."))?;
    fields.insert("shk".into(), Value::Data(placeholder));
    let mut nonce = vec![0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("No se pudo iniciar el vídeo."))?;
    fields.insert("shiv".into(), Value::Data(nonce));
    let mut body = Dictionary::new();
    body.insert("streams".into(), Value::Array(vec![item]));
    let mut request = channel.connection().mirror_stream_setup_request(id)?;
    request.body.clear();
    Value::Dictionary(body).to_writer_binary(&mut request.body)?;
    let reply = channel.request(request)?;
    ensure!(
        reply.is_success(),
        "La pantalla rechazó el vídeo ({})",
        reply.status
    );
    Ok(MirrorStreamReply::parse(&reply.body)?.data_port)
}

// Some displays wait for a response on this connection even while the
// sender is waiting for a SETUP reply on the main control connection.
pub struct Events {
    stop: std::sync::mpsc::Sender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Events {
    pub fn start(mut channel: EventChannel) -> Self {
        let (stop, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut inbox = cidermill_airplay::session::events::EventInbox::new();
            while let Ok(bytes) = channel.poll() {
                if !bytes.is_empty() {
                    let messages = inbox.push(&bytes);
                    let reply = messages.reply_bytes();
                    if messages.desynced().is_some()
                        || (!reply.is_empty() && channel.respond(&reply).is_err())
                    {
                        break;
                    }
                }
                if !matches!(
                    rx.recv_timeout(Duration::from_millis(25)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        Self {
            stop,
            worker: Some(worker),
        }
    }
}
impl Drop for Events {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn start_clock(timing: &TimingServer, peer: std::net::IpAddr, port: u16) -> Result<()> {
    // Open the bidirectional timing path before asking for media ports.
    // An inbound-only responder can deadlock behind stateful firewalls.
    if port != 0 {
        let target = SocketAddr::new(peer, port);
        for seq in 1..=3 {
            let mut packet = TimingPacket::request(NtpTimestamp::now());
            packet.seqno = seq;
            timing.socket().send_to(&packet.encode(), target)?;
            std::thread::sleep(Duration::from_millis(80));
        }
    }
    Ok(())
}

pub struct Mirror {
    channel: ControlChannel,
    _timing: TimingServer,
    _events: Option<Events>,
    data: TcpStream,
    writer: super::wire::Writer,
    sound: Option<Sound>,
    clock: Instant,
    feedback: Instant,
    last_frame: Instant,
    pub(super) output_latency: Option<Duration>,
}

impl Mirror {
    pub fn open(mut channel: ControlChannel, peer: SocketAddr, audio: bool) -> Result<Self> {
        let keys = channel
            .session_keys()
            .context("Se necesita un enlace AirPlay 2.")?;
        let stream = draw_stream_connection_id(&mut OsRng);
        let writer = super::wire::Writer::new(keys, stream)?;
        let timing =
            TimingServer::start_on(channel.connection().local_ip(), Arc::new(NtpTimestamp::now))?;
        let id = uuid::Uuid::new_v4();
        let bytes = id.as_bytes();
        let device_id = format!(
            "02:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4]
        );
        let mut params =
            SetupParams::new(device_id, id.to_string().to_uppercase(), "AirArco".into());
        params.timing_port = Some(timing.port());
        params.pairing_keyed_mirror = true;
        channel.set_timeout(Duration::from_secs(10));
        let setup = channel
            .setup(&params)
            .context("La pantalla no pudo iniciar el reloj de la sesión.")?;
        channel.set_timeout(Duration::from_secs(5));
        let events = if setup.event_port > 0 {
            Some(
                channel
                    .open_event_channel(setup.event_port)
                    .context("No se pudo conectar el canal de eventos.")?,
            )
        } else {
            None
        };
        let events = events.map(Events::start);
        start_clock(&timing, peer.ip(), setup.timing_port)?;
        let info = channel.connection().info_request();
        let reply = channel
            .request(info)
            .context("No se pudo leer la información de la pantalla.")?;
        let output_latency = super::calibration::reported(&reply.body);
        let clock = Instant::now();
        let sound = if audio {
            Some(
                Sound::open(&mut channel, peer, clock)
                    .context("La pantalla no pudo iniciar el audio.")?,
            )
        } else {
            channel
                .record()
                .context("La pantalla rechazó el inicio de la sesión.")?;
            None
        };
        let port =
            video_endpoint(&mut channel, stream).context("La pantalla no abrió el canal H.264.")?;
        let data =
            TcpStream::connect_timeout(&SocketAddr::new(peer.ip(), port), Duration::from_secs(4))?;
        data.set_nodelay(true)?;
        data.set_write_timeout(Some(Duration::from_secs(3)))?;
        Ok(Self {
            channel,
            _timing: timing,
            _events: events,
            data,
            writer,
            sound,
            clock,
            feedback: clock,
            last_frame: clock,
            output_latency,
        })
    }
    pub fn tick(&mut self) -> Result<()> {
        if let Some(sound) = &mut self.sound {
            match sound.state.poll(self.clock.elapsed()) {
                Action::Send { request, .. } => sound
                    .state
                    .on_response(&self.channel.session_request(request)?)?,
                Action::Wait => {}
                _ => bail!("La pantalla terminó la sesión."),
            }
        } else if self.feedback.elapsed() >= Duration::from_secs(2) {
            self.channel.feedback()?;
            self.feedback = Instant::now();
        }
        if self.last_frame.elapsed() >= Duration::from_secs(1) {
            super::wire::Writer::heartbeat(&mut self.data)?;
            self.last_frame = Instant::now();
        }
        Ok(())
    }
    pub fn picture(&mut self, annex_b: &[u8], timestamp: NtpTimestamp) -> Result<()> {
        self.writer.send(
            &mut self.data,
            annex_b,
            timestamp.wrapping_add(Duration::from_millis(u64::from(VIDEO_LEAD_MS))),
        )?;
        self.last_frame = Instant::now();
        Ok(())
    }
    pub fn finish_audio(&mut self) -> Result<()> {
        if let Some(sound) = &mut self.sound
            && !sound.partial.is_empty()
        {
            let zeros = [0i16; SAMPLES];
            sound.send(
                &zeros[..SAMPLES - sound.partial.len()],
                self.clock.elapsed(),
                NtpTimestamp::now(),
            )?;
        }
        Ok(())
    }

    pub fn audio(&mut self, pcm: &[i16], captured: NtpTimestamp) -> Result<()> {
        ensure!(pcm.len().is_multiple_of(2));
        if let Some(sound) = &mut self.sound {
            sound.send(pcm, self.clock.elapsed(), captured)?;
        }
        Ok(())
    }
}
impl Drop for Mirror {
    fn drop(&mut self) {
        self.channel.set_timeout(Duration::from_millis(650));
        let _ = self.channel.mirror_teardown();
        let _ = self.channel.teardown();
    }
}
