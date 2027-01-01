//! Windows audio transport. WASAPI clocks the packets. Every receiver uses
//! the same sample number and NTP origin, even after a retransmission.
use anyhow::{Context, Result, bail, ensure};
use cidermill_airplay::{
    Auth, ControlChannel, MediaSession, NtpTimestamp, OsRng, Protocol, RtpTimestamp,
    audio::{
        Action, AlacConfig, AudioPacketizer, AudioSendConfig, AudioSendState, SendTimeline,
        StreamFormat, StreamType, TimingMode,
        rtp::{RetransmitRequest, retransmit_reply},
    },
    pairing::TransientStyle,
    raop::{self, RaopPacketizer, RaopSender, RaopSenderConfig},
    timing::TimingServer,
};
use std::{
    collections::VecDeque,
    net::{SocketAddr, UdpSocket},
    sync::Arc,
    time::{Duration, Instant},
};

const FORMAT: StreamFormat = StreamFormat::ALAC_44100_16_STEREO;
pub const SAMPLES: usize = FORMAT.frames_per_packet as usize * 2;
const LATENCY: u32 = 44_100;
const TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub addr: SocketAddr,
    pub modern: bool,
}

// One RTP origin for a single group. A new connection still uses fresh
// sequence numbers, keys and identifiers provided by the protocol library.
pub fn origin() -> RtpTimestamp {
    RtpTimestamp::new(NtpTimestamp::now().to_bits() as u32)
}

pub fn timeline(base: RtpTimestamp) -> SendTimeline {
    SendTimeline::new(NtpTimestamp::now(), base, FORMAT.sample_rate)
}

enum Stream {
    Modern {
        _session: MediaSession,
        state: Box<AudioSendState>,
        packetizer: AudioPacketizer,
    },
    Classic {
        _timing: TimingServer,
        state: RaopSender,
        packetizer: RaopPacketizer,
    },
}

struct CachedPacket {
    sequence: u16,
    bytes: Vec<u8>,
}

pub struct Session {
    channel: ControlChannel,
    data: UdpSocket,
    control: UdpSocket,
    peer: SocketAddr,
    stream: Stream,
    clock: Instant,
    feedback: Instant,
    frame: u64,
    history: VecDeque<CachedPacket>,
}

impl Session {
    pub fn connect(target: Target, base: RtpTimestamp) -> Result<Self> {
        let ip = target.addr.ip();
        let mut channel = ControlChannel::builder(ip.to_string())
            .port(target.addr.port())
            .timeout(TIMEOUT)
            .protocol(Protocol::Rtsp)
            .connect()?;
        let local = channel.connection().local_ip();
        let control = UdpSocket::bind((local, 0))?;
        control.set_nonblocking(true)?;
        let port = control.local_addr()?.port();
        let data = UdpSocket::bind((local, 0))?;
        let clock = Instant::now();
        let mut peer = SocketAddr::new(ip, 0);
        let stream = if target.modern {
            channel
                .authenticate(Auth::Transient(TransientStyle::default()), &mut OsRng)
                .context("El receptor no permite una sesión AirPlay temporal.")?;
            let media = channel.start_media_session()?;
            let cfg = AudioSendConfig::generate(
                channel.connection(),
                StreamType::Realtime,
                FORMAT,
                port,
                TimingMode::Ntp,
                &mut OsRng,
            )
            .with_first_timestamp(base);
            let mut state = AudioSendState::new(cfg);
            loop {
                match state.poll(clock.elapsed()) {
                    Action::Send { request, .. } => {
                        state.on_response(&channel.session_request(request)?)?
                    }
                    Action::ConnectData {
                        data_port,
                        control_port,
                        ..
                    } => {
                        peer.set_port(control_port);
                        data.connect((ip, data_port))?;
                        state.data_connected();
                    }
                    Action::StartStreaming { .. } => break,
                    Action::Failed { reason, .. } => bail!("{reason}"),
                    _ => bail!("Respuesta de audio AirPlay inesperada."),
                }
            }
            Stream::Modern {
                _session: media,
                packetizer: state.packetizer()?,
                state: Box::new(state),
            }
        } else {
            // Only a receiver advertised as legacy may use clear RAOP.
            // Never downgrade a rejected AirPlay 2 pairing.
            let timing = TimingServer::start_on(local, Arc::new(NtpTimestamp::now))?;
            let cfg = RaopSenderConfig::new(
                channel.connection(),
                ip,
                AlacConfig::for_format(&FORMAT)?,
                port,
                timing.port(),
            );
            let mut state = RaopSender::new(cfg, &mut OsRng)?;
            loop {
                match state.poll() {
                    raop::Action::Send { request, .. } => {
                        state.on_result(channel.request(request))?
                    }
                    raop::Action::ConnectData {
                        server_port,
                        control_port,
                        ..
                    } => {
                        peer.set_port(control_port);
                        data.connect((ip, server_port))?;
                        state.data_connected(base);
                    }
                    raop::Action::StartStreaming { .. } => break,
                    raop::Action::Failed(e) => return Err(e.into()),
                    _ => bail!("Respuesta RAOP inesperada."),
                }
            }
            Stream::Classic {
                _timing: timing,
                packetizer: state.packetizer()?,
                state,
            }
        };
        Ok(Self {
            channel,
            data,
            control,
            peer,
            stream,
            clock,
            feedback: Instant::now(),
            frame: 0,
            history: VecDeque::with_capacity(256),
        })
    }

    fn service_control(&mut self, time: SendTimeline) -> Result<()> {
        if self.peer.port() == 0 {
            return Ok(());
        }
        // Limit work from the network per audio packet and only send cached
        // frames to the control endpoint negotiated with this receiver.
        let mut buf = [0; 64];
        for _ in 0..4 {
            let Ok((n, source)) = self.control.recv_from(&mut buf) else {
                break;
            };
            if source != self.peer {
                continue;
            }
            if let Ok(req) = RetransmitRequest::parse(&buf[..n]) {
                for seq in req.lost_sequences().take(16) {
                    if let Some(packet) = self.history.iter().find(|p| p.sequence == seq) {
                        let _ = self
                            .control
                            .send_to(&retransmit_reply(req.sequence, &packet.bytes), self.peer);
                    }
                }
            }
        }
        if self
            .frame
            .is_multiple_of(125 * u64::from(FORMAT.frames_per_packet))
        {
            let sync = time.sync_packet(self.frame == 0, self.frame, LATENCY);
            self.control.send_to(&sync.encode(), self.peer)?;
        }
        Ok(())
    }

    pub fn send(&mut self, time: SendTimeline, samples: &[i32]) -> Result<()> {
        ensure!(samples.len() == SAMPLES, "Tamaño de audio incorrecto.");
        self.service_control(time)?;
        let (sequence, bytes) = match &mut self.stream {
            Stream::Modern {
                state, packetizer, ..
            } => {
                match state.poll(self.clock.elapsed()) {
                    Action::Send { request, .. } => {
                        state.on_response(&self.channel.session_request(request)?)?
                    }
                    Action::Wait => (),
                    _ => bail!("El receptor terminó la sesión AirPlay."),
                }
                (
                    packetizer.next_sequence() as u16,
                    packetizer.packet(samples)?,
                )
            }
            Stream::Classic {
                state, packetizer, ..
            } => {
                if self.feedback.elapsed() > Duration::from_secs(15) {
                    let options = state.requests().options(self.channel.connection());
                    self.channel.request(options)?;
                    self.feedback = Instant::now();
                }
                let packet = packetizer.packetize(time.rtp_of(self.frame), samples)?;
                (packet.sequence, packet.bytes)
            }
        };
        self.data.send(&bytes)?;
        self.frame += u64::from(FORMAT.frames_per_packet);
        if self.history.len() == 256 {
            self.history.pop_front();
        }
        self.history.push_back(CachedPacket { sequence, bytes });
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.channel.set_timeout(Duration::from_millis(600));
        match &self.stream {
            Stream::Classic { state, .. } => {
                let request = state.requests().teardown(self.channel.connection());
                let _ = self.channel.request(request);
            }
            Stream::Modern { .. } => {
                let _ = self.channel.teardown();
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod modern_test;
