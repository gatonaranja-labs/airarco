//! Use the receiver API on loopback to exercise the public sender paths,
//! including PIN pairing and reconnecting from a temporary pairing store.
use super::*;
use anyhow::bail;
use cidermill_airplay::{
    NtpTimestamp, OsRng,
    receiver::{
        PortKind, RealtimeReceiver, ReceiverConfig, ReceiverConnection, ReceiverEvent,
        ReceiverIdentity,
    },
};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket},
    time::Instant,
};

const TIMEOUT: Duration = Duration::from_secs(8);
const LOCAL: (Ipv4Addr, u16) = (Ipv4Addr::LOCALHOST, 0);

fn accept(listener: &TcpListener) -> Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(TIMEOUT))?;
                socket.set_write_timeout(Some(TIMEOUT))?;
                return Ok(socket);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn receive_movie(mut socket: TcpStream, key: [u8; 32]) -> Result<Vec<NtpTimestamp>> {
    use chacha20poly1305::{ChaCha20Poly1305, KeyInit, aead::AeadInOut};
    use cidermill_airplay::mirror::{
        AvcConfig, HEADER_LEN, MAX_FRAME_BYTES, PacketHeader, PayloadKind, avc,
    };
    let cipher = ChaCha20Poly1305::new(&key.into());
    let mut frame_times = Vec::new();
    let mut frames = 0u64;
    let mut keyframe = false;
    let mut config = false;
    let start = Instant::now();
    while start.elapsed() < TIMEOUT {
        let mut raw = [0u8; HEADER_LEN];
        if socket.read(&mut raw[..1])? == 0 {
            break;
        }
        socket.read_exact(&mut raw[1..])?;
        let header = PacketHeader::decode(&raw)?;
        ensure!(header.payload_len <= MAX_FRAME_BYTES);
        let mut payload = vec![0; header.payload_len as usize];
        socket.read_exact(&mut payload)?;
        match header.kind {
            PayloadKind::CodecConfig => {
                let data = payload
                    .strip_suffix(&[2, 0, 0, 0])
                    .context("missing HAP trailer")?;
                let params = AvcConfig::parse(data)?;
                let size = avc::parse_sps(&params.sps)?;
                ensure!((size.width, size.height) == (640, 360));
                config = true;
            }
            PayloadKind::Video => {
                ensure!(config);
                let mut nonce = [0u8; 12];
                nonce[4..].copy_from_slice(&frames.to_le_bytes());
                cipher
                    .decrypt_in_place(&nonce.into(), &raw, &mut payload)
                    .map_err(|_| anyhow::anyhow!("receiver could not authenticate frame"))?;
                let nals = avc::split_avcc(&payload)?;
                let idr = nals.iter().any(|n| avc::nal_type(n) == Some(avc::NAL_IDR));
                ensure!(idr == header.is_idr());
                frame_times.push(cidermill_airplay::mirror::packet::ntp_from_header(
                    header.timestamp,
                ));
                keyframe |= idr;
                frames += 1;
            }
            PayloadKind::Heartbeat => {}
            _ => bail!("unexpected packet"),
        }
    }
    ensure!(
        frames == 48 && keyframe,
        "received {frames} frames, IDR={keyframe}"
    );
    frame_times.sort_by_key(|t| t.to_bits());
    Ok(frame_times)
}

/// Decode the receiver's actual UDP content. A successful socket write
/// alone cannot tell us whether a tone is intact or correctly timed.
fn receive_sound(
    mut sound: RealtimeReceiver,
    data: UdpSocket,
    control: UdpSocket,
) -> Result<Vec<NtpTimestamp>> {
    use cidermill_airplay::audio::rtp::SyncPacket;
    let mut buf = [0; 4096];
    control.set_read_timeout(Some(TIMEOUT))?;
    data.set_read_timeout(Some(Duration::from_secs(2)))?;
    let n = control.recv(&mut buf)?;
    let sync = SyncPacket::parse(&buf[..n])?;
    ensure!(sync.first && sync.flags == 4);
    ensure!(sync.now.frames_since(sync.now_without_latency) == 11_025);
    let mut mono = Vec::new();
    while mono.len() < 82_000 {
        let n = data.recv(&mut buf)?;
        sound.on_data(&buf[..n])?;
        let pcm = sound.next_pcm()?.context("no audio received")?;
        ensure!((pcm.sample_rate, pcm.channels) == (44100, 2) && !pcm.concealed);
        ensure!(
            pcm.timestamp == sync.now.wrapping_add(mono.len() as u32),
            "discontinuous RTP"
        );
        mono.extend(pcm.samples.as_chunks::<2>().0.iter().map(|pair| pair[0]));
    }
    let n = control.recv(&mut buf)?;
    let later = SyncPacket::parse(&buf[..n])?;
    let advance = later.now.frames_since(sync.now);
    let drift = later.ntp.secs_f64_since(sync.ntp) - f64::from(advance) / 44100.;
    ensure!(drift.abs() < 0.00003, "clock drift {drift}");
    let mut pulses = Vec::new();
    for i in 0..2 {
        let segment = &mono[i * 44100..(i * 44100 + 35_000)];
        let loud = |s: &i16| s.unsigned_abs() > 80;
        let left = segment.iter().position(loud).context("missing tone")?;
        let right = segment.iter().rposition(loud).unwrap();
        let n = segment[left..=right]
            .windows(2)
            .filter(|w| w[0] <= 0 && w[1] > 0)
            .count();
        let hz = n as f64 * 44100. / (right - left) as f64;
        ensure!(
            (635.0..685.0).contains(&hz),
            "distorted tone, frequency {hz}"
        );
        ensure!(
            segment.iter().all(|s| s.unsigned_abs() < 1000),
            "unexpected peak"
        );
        let center = (left + right) / 2 + i * 44100;
        let time = sync
            .ntp
            .wrapping_add_secs_f64((11025 + center) as f64 / 44100.);
        pulses.push(time);
    }
    Ok(pulses)
}

fn receiver(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    expected: Vec<u8>,
    expected_advance: Duration,
) -> Result<()> {
    let addr = listener.local_addr()?;
    let identity = ReceiverIdentity::generate("AirArco loopback", &mut OsRng);
    let config = ReceiverConfig::builder(identity, addr.port())
        .fixed_pin("1234")
        .url_playback(true)
        .mirroring(true)
        .build();
    let events = TcpListener::bind(LOCAL)?;
    let video = TcpListener::bind(LOCAL)?;
    let data = UdpSocket::bind(LOCAL)?;
    data.set_read_timeout(Some(TIMEOUT))?;
    let audio = UdpSocket::bind(LOCAL)?;
    let mut ports = |kind| {
        Ok(match kind {
            PortKind::Event => events.local_addr().unwrap().port(),
            PortKind::MirrorData => video.local_addr().unwrap().port(),
            PortKind::AudioControl => audio.local_addr().unwrap().port(),
            PortKind::AudioData => data.local_addr().unwrap().port(),
            _ => panic!("unexpected port {kind:?}"),
        })
    };
    let mut fetched = false;
    let mut stopped = false;
    let mut frames = None;
    let mut sound = None;
    let mut played_audio = false;
    for _ in 0..5 {
        // Pair, play, use the same identity for desktop audio, decline
        // another /play, then accept an authenticated mirror session.
        let mut conn = ReceiverConnection::new(config.clone(), addr.ip(), Box::new(OsRng));
        let mut socket = accept(&listener)?;
        conn.set_peer_ip(socket.peer_addr()?.ip());
        let mut event_socket = None;
        let mut desktop = None;
        let mut buf = [0; 8192];
        let clock = Instant::now();
        while clock.elapsed() < TIMEOUT {
            let n = socket.read(&mut buf)?;
            if n == 0 {
                break;
            }
            let response = conn.receive(&buf[..n], &mut ports, clock.elapsed())?;
            socket.write_all(&response)?;
            while let Some(event) = conn.poll_event() {
                match event {
                    ReceiverEvent::SessionSetup { .. } => {
                        ensure!(conn.is_encrypted());
                        event_socket = Some(accept(&events)?);
                    }
                    ReceiverEvent::PlayUrl { url, .. } => {
                        ensure!(url.starts_with("http://127.0.0.1:"));
                        let bytes = ureq::get(&url).call()?.body_mut().read_to_vec()?;
                        ensure!(bytes == expected);
                        fetched = true;
                        stop.store(true, Ordering::Release);
                    }
                    ReceiverEvent::StopPlayback => {
                        stopped = true;
                        config.switches().set_url_playback(false);
                    }
                    ReceiverEvent::MirrorStream {
                        stream_connection_id,
                        ..
                    } => {
                        let socket = accept(&video)?;
                        let (reader, _) = conn
                            .session_keys()
                            .context("missing HAP session")?
                            .data_stream_keys(stream_connection_id.try_into()?)?;
                        frames = Some(thread::spawn(move || receive_movie(socket, reader)));
                    }
                    ReceiverEvent::AudioStream(stream) => {
                        ensure!(!stream.unencrypted);
                        let receiver = RealtimeReceiver::new(stream.shared_key, stream.format)?;
                        if !played_audio {
                            // Let the control loop finish RECORD and FLUSH
                            // before waiting for the first UDP packet.
                            desktop = Some(receiver);
                            continue;
                        }
                        let data = data.try_clone()?;
                        let control = audio.try_clone()?;
                        sound = Some(thread::spawn(move || {
                            receive_sound(receiver, data, control)
                        }));
                    }
                    ReceiverEvent::Teardown {
                        whole_session: true,
                    } => {
                        ensure!(event_socket.is_some());
                        if let Some(mut receiver) = desktop.take() {
                            audio.set_read_timeout(Some(TIMEOUT))?;
                            audio.recv(&mut buf)?;
                            let n = data.recv(&mut buf)?;
                            receiver.on_data(&buf[..n])?;
                            let block = receiver.next_pcm()?.context("missing paired audio")?;
                            ensure!(
                                !block.concealed && block.samples == [17; crate::sender::SAMPLES]
                            );
                            played_audio = true;
                        }
                        if let Some(thread) = frames.take() {
                            let video = thread.join().unwrap()?;
                            let pulses = sound
                                .take()
                                .context("audio stream missing")?
                                .join()
                                .unwrap()?;
                            for (index, pulse) in pulses.iter().enumerate() {
                                // The middle of each 100 ms tone is 50 ms after the corresponding frame.
                                let difference = pulse.secs_f64_since(video[12 + index * 24])
                                    - 0.05
                                    + expected_advance.as_secs_f64();
                                eprintln!("pulse {index} AV timing error {difference:.5} s");
                                ensure!(
                                    difference.abs() < 0.005,
                                    "audio/video mismatch {difference} s"
                                );
                            }
                            ensure!(fetched && stopped && played_audio);
                            return Ok(());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    bail!("missing mirror teardown")
}

#[test]
#[ignore = "uses the local media fixture from tests/video.sh"]
fn pair_play_stop_and_reconnect_to_stream_video_and_audio() -> Result<()> {
    for key in ["AIRARCO_VIDEO_FILE", "AIRARCO_MP3"] {
        let path = PathBuf::from(std::env::var_os(key).unwrap());
        verify_playback(&path, file_input(&path)?, Duration::ZERO).context(key)?;
    }
    let path = PathBuf::from(std::env::var_os("AIRARCO_VIDEO_FILE").unwrap());
    let advance = Duration::from_millis(120);
    verify_playback(&path, file_input(&path)?, advance).context("calibrated file")?;
    let url = url_input(&std::env::var("AIRARCO_VIDEO_URL")?)?;
    verify_playback(&path, url, advance).context("calibrated URL")
}

fn verify_playback(path: &Path, source: Input, advance: Duration) -> Result<()> {
    let expected = std::fs::read(path)?;
    let listener = TcpListener::bind(LOCAL)?;
    let endpoint = listener.local_addr()?;
    let d = Display {
        name: "Loopback".into(),
        endpoint,
        id: "test".into(),
        password: false,
        modern: true,
        direct: true,
        mirror: true,
        audio: true,
        model: "Test".into(),
        paired: false,
        pin: true,
        restricted: false,
    };
    let tmp = tempfile::tempdir()?;
    let key = tmp.path().join("receiver");
    let ctl = Controller::new(|_| {});
    let cancel = ctl.cancel.clone();
    let peer = thread::spawn(move || receiver(listener, cancel, expected, advance));
    let result = (|| -> Result<()> {
        let channel = pairing::authorized(&d, &key, false, || Ok(Some("1234".into())))?.unwrap();
        ensure!(channel.is_encrypted());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(key.metadata()?.permissions().mode() & 0o077 == 0);
        }
        playback::cast(&ctl, &d, channel, file_input(path)?, || {
            bail!("unexpected retry")
        })?;
        ensure!(ctl.cancelled());
        let reconnect = || {
            pairing::authorized(&d, &key, false, || bail!("unexpected PIN prompt"))?
                .context("missing pairing")
        };
        {
            // Reuse the paired TV without opening video or the desktop monitor.
            let mut audio = output::AudioOnly::connect(endpoint, reconnect()?)?;
            audio.push(&[17; 114])?;
            audio.push(&[17; crate::sender::SAMPLES - 114])?;
        }
        let mut playback = Controller::new(|_| {});
        playback.trial_advance = Some(advance);
        playback::cast(&playback, &d, reconnect()?, source, reconnect)
    })();
    let received = peer.join().unwrap();
    if result.is_err() {
        eprintln!("receiver result: {received:?}");
    }
    result?;
    received
}

#[test]
fn starts_the_clock_from_the_advertised_port() -> Result<()> {
    use cidermill_airplay::{
        NtpTimestamp,
        timing::{TimingPacket, TimingServer},
    };
    let display = UdpSocket::bind(LOCAL)?;
    display.set_read_timeout(Some(Duration::from_secs(2)))?;
    let addr = display.local_addr()?;
    let clock = TimingServer::start_on(addr.ip(), Arc::new(NtpTimestamp::now))?;
    mirror::start_clock(&clock, addr.ip(), addr.port())?;
    for n in 1..=3 {
        let mut packet = [0u8; 128];
        let (size, source) = display.recv_from(&mut packet)?;
        assert_eq!(source.port(), clock.port());
        let timing = TimingPacket::parse(&packet[..size])?;
        assert!(timing.is_request());
        assert_eq!(timing.seqno, n);
    }
    Ok(())
}
