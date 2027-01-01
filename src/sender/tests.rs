use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};

/// An isolated legacy receiver. No audio device, multicast or LAN access.
/// Validate the RTSP lifecycle and actual RTP, sync and recovery datagrams.
#[test]
fn legacy_stream_retransmits_and_tears_down() -> Result<()> {
    let rtsp = TcpListener::bind("127.0.0.1:0")?;
    let addr = rtsp.local_addr()?;
    let udp = UdpSocket::bind("127.0.0.1:0")?;
    let ctrl = UdpSocket::bind("127.0.0.1:0")?;
    let port = udp.local_addr()?.port();
    let feedback = ctrl.local_addr()?.port();
    udp.set_read_timeout(Some(TIMEOUT))?;
    ctrl.set_read_timeout(Some(TIMEOUT))?;
    let server = thread::spawn(move || -> Result<()> {
        let (socket, _) = rtsp.accept()?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        let mut reader = BufReader::new(socket);
        let mut methods = Vec::new();
        loop {
            let mut request = String::new();
            ensure!(reader.read_line(&mut request)? > 0, "unexpected disconnect");
            let method = request.split_whitespace().next().unwrap();
            methods.push(method.to_owned());
            let (mut seq, mut len) = (0, 0);
            loop {
                let mut header = String::new();
                ensure!(reader.read_line(&mut header)? > 0);
                if header.trim().is_empty() {
                    break;
                }
                if let Some((key, value)) = header.split_once(':') {
                    match key.to_lowercase().as_str() {
                        "cseq" => seq = value.trim().parse::<u32>()?,
                        "content-length" => len = value.trim().parse()?,
                        _ => {}
                    }
                }
            }
            reader.read_exact(&mut vec![0; len])?;
            let extra = if method == "SETUP" {
                format!(
                    "Session: 7\r\nTransport: RTP/AVP/UDP;unicast;mode=record;server_port={port};control_port={feedback}\r\n"
                )
            } else {
                String::new()
            };
            write!(
                reader.get_mut(),
                "RTSP/1.0 200 OK\r\nCSeq: {seq}\r\n{extra}Content-Length: 0\r\n\r\n"
            )?;
            if method == "TEARDOWN" {
                break;
            }
        }
        assert_eq!(
            methods,
            [
                "OPTIONS", "ANNOUNCE", "SETUP", "RECORD", "FLUSH", "TEARDOWN"
            ]
        );
        Ok(())
    });
    let base = origin();
    let mut session = Session::connect(
        Target {
            addr,
            modern: false,
        },
        base,
        None,
    )?;
    let clock = timeline(base);
    assert!(session.send(clock, &[0; 2]).is_err());
    session.send(clock, &[17; SAMPLES])?;
    let mut sync = [0; 64];
    let (len, src) = ctrl.recv_from(&mut sync)?;
    assert_eq!(sync[..len], clock.sync_packet(true, 0, LATENCY).encode());
    let mut data = [0; 2048];
    let n = udp.recv(&mut data)?;
    assert_eq!(&data[4..8], &base.get().to_be_bytes());
    let seq = u16::from_be_bytes([data[2], data[3]]);
    let request = RetransmitRequest::new(13, seq, 1);
    ctrl.send_to(&request.encode(), src)?;
    let mut response = [0; 2048];
    ctrl.set_read_timeout(Some(Duration::from_millis(100)))?;
    let mut received = false;
    for _ in 0..10 {
        session.send(clock, &[0; SAMPLES])?;
        if let Ok(len) = ctrl.recv(&mut response) {
            assert_eq!(response[..len], retransmit_reply(13, &data[..n]));
            received = true;
            break;
        }
    }
    assert!(received);
    drop(session);
    server.join().unwrap()
}
