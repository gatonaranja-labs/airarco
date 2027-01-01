//! Verify our sender against a real AirPlay 2 receiver state machine on loopback.
//! Both peers use the public protocol APIs. No discovery or audio device is used.
use super::*;
use cidermill_airplay::receiver::{
    PortKind, RealtimeReceiver, ReceiverConfig, ReceiverConnection, ReceiverEvent, ReceiverIdentity,
};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
};

fn accept(listener: &TcpListener) -> Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(TIMEOUT))?;
                stream.set_write_timeout(Some(TIMEOUT))?;
                return Ok(stream);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(err) => return Err(err.into()),
        }
    }
}

fn receive(listener: TcpListener, data_port: u16, ctrl_port: u16) -> Result<RealtimeReceiver> {
    let local = listener.local_addr()?;
    let events = TcpListener::bind((local.ip(), 0))?;
    let event_port = events.local_addr()?.port();
    let mut ports = |kind| {
        Ok(match kind {
            PortKind::Event => event_port,
            PortKind::AudioData => data_port,
            PortKind::AudioControl => ctrl_port,
            _ => panic!("unexpected receiver port {kind:?}"),
        })
    };
    let identity = ReceiverIdentity::generate("AirArco loopback", &mut OsRng);
    let config = ReceiverConfig::builder(identity, local.port())
        .allow_transient(true)
        .build();
    let mut connection = ReceiverConnection::new(config, local.ip(), Box::new(OsRng));
    let mut socket = accept(&listener)?;
    connection.set_peer_ip(socket.peer_addr()?.ip());
    let mut event_socket = None;
    let mut receiver = None;
    let mut recorded = false;
    let mut buf = [0; 8192];
    let clock = Instant::now();
    while clock.elapsed() < TIMEOUT * 4 {
        let count = socket.read(&mut buf)?;
        ensure!(count > 0, "control connection closed before TEARDOWN");
        let response = connection.receive(&buf[..count], &mut ports, clock.elapsed())?;
        socket.write_all(&response)?;
        while let Some(event) = connection.poll_event() {
            match event {
                ReceiverEvent::SessionSetup { .. } => {
                    ensure!(connection.is_encrypted());
                    event_socket = Some(accept(&events)?);
                }
                ReceiverEvent::AudioStream(stream) => {
                    ensure!(!stream.unencrypted);
                    receiver = Some(RealtimeReceiver::new(stream.shared_key, stream.format)?);
                }
                ReceiverEvent::Record => recorded = true,
                ReceiverEvent::Teardown {
                    whole_session: true,
                } => {
                    ensure!(recorded && event_socket.is_some());
                    return receiver.context("no realtime stream negotiated");
                }
                _ => {}
            }
        }
    }
    bail!("control session timed out")
}

#[test]
fn encrypted_realtime_stream_round_trips_stereo_and_tears_down() -> Result<()> {
    let bind = (Ipv4Addr::LOCALHOST, 0);
    let listener = TcpListener::bind(bind)?;
    let addr = listener.local_addr()?;
    let data = UdpSocket::bind(bind)?;
    let control = UdpSocket::bind(bind)?;
    data.set_read_timeout(Some(TIMEOUT))?;
    control.set_read_timeout(Some(TIMEOUT))?;
    let data_port = data.local_addr()?.port();
    let ctrl_port = control.local_addr()?.port();
    let peer = thread::spawn(move || receive(listener, data_port, ctrl_port));
    let base = RtpTimestamp::new(u32::MAX - 100);
    let time = timeline(base);
    let samples = std::array::from_fn::<_, SAMPLES, _>(|i| i as i32 - 357);
    let result = (|| -> Result<()> {
        let mut sender = Session::connect(Target { addr, modern: true }, base, None)?;
        sender.send(time, &samples)?;
        sender.send(time, &[0; SAMPLES])?;
        Ok(())
    })();
    let receiver = peer.join().expect("test receiver panicked");
    result?;
    let mut receiver = receiver?;
    let mut packet = [0; 4096];
    let len = control.recv(&mut packet)?;
    assert_eq!(&packet[..len], &time.sync_packet(true, 0, LATENCY).encode());
    for n in 0..2 {
        let len = data.recv(&mut packet)?;
        receiver.on_data(&packet[..len])?;
        let pcm = receiver.next_pcm()?.context("no decoded audio")?;
        assert_eq!(
            pcm.timestamp,
            base.wrapping_add(n * FORMAT.frames_per_packet)
        );
        assert_eq!(
            (pcm.channels, pcm.sample_rate, pcm.concealed),
            (2, 44_100, false)
        );
        if n == 0 {
            assert_eq!(pcm.samples, samples.map(|v| v as i16));
        } else {
            assert_eq!(pcm.samples, [0; SAMPLES]);
        }
    }
    Ok(())
}
