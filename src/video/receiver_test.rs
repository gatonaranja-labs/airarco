//! Use the receiver API on loopback to exercise the public sender paths,
//! including PIN pairing and reconnecting from a temporary pairing store.
use super::*;
use anyhow::bail;
use cidermill_airplay::{
    OsRng,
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

fn receive_movie(mut socket: TcpStream, key: [u8; 32]) -> Result<()> {
    use chacha20poly1305::{ChaCha20Poly1305, KeyInit, aead::AeadInOut};
    use cidermill_airplay::mirror::{
        AvcConfig, HEADER_LEN, MAX_FRAME_BYTES, PacketHeader, PayloadKind, avc,
    };
    let cipher = ChaCha20Poly1305::new(&key.into());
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
    Ok(())
}
fn receiver(listener: TcpListener, stop: Arc<AtomicBool>, expected: Vec<u8>) -> Result<()> {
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
    for _ in 0..3 {
        // Pair, verify + direct playback, reconnect + mirror.
        let mut conn = ReceiverConnection::new(config.clone(), addr.ip(), Box::new(OsRng));
        let mut socket = accept(&listener)?;
        conn.set_peer_ip(socket.peer_addr()?.ip());
        let mut event_socket = None;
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
                    ReceiverEvent::StopPlayback => stopped = true,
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
                        sound = Some(RealtimeReceiver::new(stream.shared_key, stream.format)?);
                    }
                    ReceiverEvent::Teardown {
                        whole_session: true,
                    } => {
                        ensure!(event_socket.is_some());
                        if let Some(thread) = frames.take() {
                            thread.join().unwrap()?;
                            let mut sound = sound.context("audio stream missing")?;
                            let n = data.recv(&mut buf)?;
                            sound.on_data(&buf[..n])?;
                            let pcm = sound.next_pcm()?.context("no audio received")?;
                            ensure!((pcm.sample_rate, pcm.channels) == (44100, 2));
                            ensure!(fetched && stopped);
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
    let path = PathBuf::from(std::env::var_os("AIRARCO_VIDEO_FILE").unwrap());
    let expected = std::fs::read(&path)?;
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
        model: "Test".into(),
        paired: false,
        pin: true,
        restricted: false,
    };
    let tmp = tempfile::tempdir()?;
    let key = tmp.path().join("receiver");
    let ctl = Controller::new(|_| {});
    let cancel = ctl.cancel.clone();
    let peer = thread::spawn(move || receiver(listener, cancel, expected));
    let result = (|| -> Result<()> {
        let channel = pairing::authorized(&d, &key, false, || Ok(Some("1234".into())))?.unwrap();
        ensure!(channel.is_encrypted());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(key.metadata()?.permissions().mode() & 0o077 == 0);
        }
        playback::play(&ctl, channel, endpoint.ip(), file_input(&path)?)?;
        ensure!(ctl.cancelled());
        let channel =
            pairing::authorized(&d, &key, false, || bail!("unexpected PIN prompt"))?.unwrap();
        media::Movie::open(file_input(&path)?)?.send(&Controller::new(|_| {}), channel, endpoint)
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
