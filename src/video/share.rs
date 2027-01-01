//! Browser consent on loopback. The page cannot pick a source on the user's
//! behalf. Only the one same-origin session may submit encoded frames.
use super::{Controller, http, mirror::Mirror};
use anyhow::{Context, Result, bail, ensure};
use cidermill_airplay::{ControlChannel, NtpTimestamp};
use std::{
    io::{self, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket,
    handshake::server::{ErrorResponse, Request, Response},
    protocol::WebSocketConfig,
};

// Binary messages carry the track, capture time in microseconds, then media.
// The encoder can deliver a video frame after a later block of sound.
const HEADER: usize = 9;
const MAX_MESSAGE: usize = 4 * 1024 * 1024 + HEADER;

#[derive(Default)]
struct CaptureClock {
    first: Option<(u64, NtpTimestamp)>,
}

impl CaptureClock {
    fn read<'a>(
        &mut self,
        bytes: &'a [u8],
        now: NtpTimestamp,
    ) -> Result<(u8, NtpTimestamp, &'a [u8])> {
        ensure!(bytes.len() > HEADER, "Captura incompleta.");
        let micros = u64::from_le_bytes(bytes[1..HEADER].try_into()?);
        let (start, origin) = *self.first.get_or_insert((micros, now));
        let delta = (i128::from(micros) - i128::from(start)) as f64 / 1_000_000.;
        ensure!(
            (delta - now.secs_f64_since(origin)).abs() < 3.,
            "Se perdió la sincronización de la captura."
        );
        Ok((
            bytes[0],
            origin.wrapping_add_secs_f64(delta),
            &bytes[HEADER..],
        ))
    }
}

pub struct Page {
    listener: TcpListener,
    host: String,
    path: String,
}
impl Page {
    pub fn new() -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            host: listener.local_addr()?.to_string(),
            path: format!("/{}", http::token()?),
            listener,
        })
    }
    pub fn url(&self) -> String {
        format!("http://{}{}", self.host, self.path)
    }

    fn serve(&self, mut socket: TcpStream) -> Result<Option<WebSocket<TcpStream>>> {
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut start = [0; 6];
        let deadline = Instant::now() + Duration::from_secs(2);
        while socket.peek(&mut start)? < 6 {
            ensure!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        if &start == b"GET /w" {
            let validate = |req: &Request, response: Response| {
                if req.uri().path() == format!("/w{}", self.path)
                    && req
                        .headers()
                        .get("host")
                        .is_some_and(|v| v == self.host.as_str())
                    && req
                        .headers()
                        .get("origin")
                        .is_some_and(|v| v == format!("http://{}", self.host).as_str())
                {
                    Ok(response)
                } else {
                    let mut denied = ErrorResponse::new(None);
                    *denied.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
                    Err(denied)
                }
            };
            let cfg = WebSocketConfig::default()
                .max_frame_size(Some(MAX_MESSAGE))
                .max_message_size(Some(MAX_MESSAGE));
            let ws = tungstenite::accept_hdr_with_config(socket, validate, Some(cfg))
                .map_err(|_| anyhow::anyhow!("Conexión local no válida."))?;
            ws.get_ref()
                .set_read_timeout(Some(Duration::from_millis(100)))?;
            return Ok(Some(ws));
        }
        let buf = http::headers(&mut socket)?;
        let mut slots = [httparse::EMPTY_HEADER; 64];
        let mut req = httparse::Request::new(&mut slots);
        ensure!(req.parse(&buf)?.is_complete());
        if req.method != Some("GET")
            || req.path != Some(&self.path)
            || !req
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("host") && h.value == self.host.as_bytes())
        {
            socket.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
            return Ok(None);
        }
        let page = include_bytes!("share.html");
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; frame-ancestors 'none'; script-src 'unsafe-inline' blob:; worker-src blob:; media-src blob:; style-src 'unsafe-inline'; connect-src ws://{}\r\nConnection: close\r\n\r\n",
            page.len(),
            self.host
        )?;
        socket.write_all(page)?;
        Ok(None)
    }
    pub fn accept(&self) -> Result<Option<WebSocket<TcpStream>>> {
        match self.listener.accept() {
            Ok((socket, _)) => Ok(self.serve(socket).unwrap_or(None)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

pub fn run(
    ctl: &Controller,
    connect: impl FnOnce() -> Result<ControlChannel>,
    peer: SocketAddr,
) -> Result<()> {
    let page = Page::new()?;
    let browser = super::open_share_page(page.url())?;
    ctl.progress("Elige qué compartir en el navegador.");
    let started = Instant::now();
    let mut ws = loop {
        if ctl.cancelled() {
            return Ok(());
        }
        if let Some(ws) = page.accept()? {
            break ws;
        }
        if matches!(browser.try_recv(), Ok(false)) {
            bail!("No se pudo abrir el navegador.")
        }
        ensure!(
            started.elapsed() < Duration::from_secs(180),
            "Se agotó el tiempo de espera."
        );
        thread::sleep(Duration::from_millis(50));
    };
    drop(page);
    let result = stream(ctl, &mut ws, connect, peer);
    if result.is_err() {
        let _ = ws.send(Message::text("failed"));
    }
    let _ = ws.close(None);
    result
}

fn stream(
    ctl: &Controller,
    ws: &mut WebSocket<TcpStream>,
    connect: impl FnOnce() -> Result<ControlChannel>,
    peer: SocketAddr,
) -> Result<()> {
    let mut mirror = None;
    let mut system = false;
    let mut output: Option<super::output::Output> = None;
    let mut with_audio = false;
    let mut clock = CaptureClock::default();
    let mut setup = Some(connect);
    let handshake = Instant::now();
    while !ctl.cancelled() {
        if let Some(s) = &mut mirror {
            Mirror::tick(s)?;
            if let Some(source) = &mut output {
                loop {
                    match source.next() {
                        Ok(Some((stamp, pcm))) => s.audio(&pcm, stamp)?,
                        Ok(None) => break,
                        Err(error) => {
                            let _ = ws.send(Message::text("audio-failed"));
                            return Err(error);
                        }
                    }
                }
            }
        } else {
            ensure!(
                handshake.elapsed() < Duration::from_secs(180),
                "El navegador no inició la captura."
            );
        }
        match ws.read() {
            Ok(Message::Text(mode)) if mode == "unsupported" => {
                bail!("Se necesita un navegador con captura de pantalla y H.264.")
            }
            Ok(Message::Text(mode))
                if setup.is_some() && matches!(mode.as_str(), "video" | "stereo" | "system") =>
            {
                let channel = setup.take().unwrap()()?;
                with_audio = mode == "stereo";
                system = mode == "system";
                mirror = Some(Mirror::open(channel, peer, with_audio || system)?);
                ws.send(Message::text("ready"))?;
                ctl.progress(if system {
                    "Pantalla y audio del equipo"
                } else if with_audio {
                    "Pantalla y audio"
                } else {
                    "Pantalla sin audio"
                });
            }
            Ok(Message::Binary(bytes)) => {
                let session = mirror.as_mut().context("Sesión de captura no iniciada.")?;
                let (kind, captured, raw) = clock.read(&bytes, NtpTimestamp::now())?;
                match kind {
                    1 => {
                        session.picture(raw, captured)?;
                        if system && output.is_none() {
                            // The screen is live and the user explicitly selected
                            // the playback mix. Do not capture during pairing or setup.
                            ws.get_ref()
                                .set_read_timeout(Some(Duration::from_millis(5)))?;
                            output = Some(super::output::Output::open().inspect_err(|_| {
                                let _ = ws.send(Message::text("audio-failed"));
                            })?);
                        }
                    }
                    2 if with_audio && raw.len() <= 65536 && raw.len().is_multiple_of(4) => {
                        let pcm = raw
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .copied()
                            .map(i16::from_le_bytes)
                            .collect::<Vec<_>>();
                        session.audio(&pcm, captured)?;
                    }
                    _ => bail!("Datos de captura no válidos."),
                }
            }
            Ok(Message::Close(_)) | Err(tungstenite::Error::ConnectionClosed) => break,
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) => {}
            _ => bail!("Se perdió la conexión con el navegador."),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn preserves_capture_time_when_the_encoder_reorders_tracks() -> Result<()> {
        let mut clock = CaptureClock::default();
        let packet = |kind: u8, micros: u64| {
            [vec![kind], micros.to_le_bytes().to_vec(), vec![19; 4]].concat()
        };
        let now = NtpTimestamp::now();
        let (_, audio, _) = clock.read(&packet(2, 4_050_000), now)?;
        let later = now.wrapping_add(Duration::from_millis(60));
        let bytes = packet(1, 4_000_000);
        let (kind, picture, payload) = clock.read(&bytes, later)?;
        assert_eq!(kind, 1);
        assert_eq!(payload, &[19; 4]);
        assert!((audio.secs_f64_since(picture) - 0.05).abs() < 0.000001);
        assert!(clock.read(&bytes[..HEADER], now).is_err());
        assert!(clock.read(&packet(1, u64::MAX), now).is_err());
        Ok(())
    }

    #[test]
    fn only_the_opened_page_can_start_a_capture_session() -> Result<()> {
        let page = Page::new()?;
        let host = &page.host;
        for (origin, path, allowed) in [
            ("https://example.org".to_owned(), page.path.as_str(), false),
            (format!("http://{host}"), "/invalid", false),
            (format!("http://{host}"), page.path.as_str(), true),
        ] {
            let mut client = TcpStream::connect(host)?;
            client.set_read_timeout(Some(Duration::from_secs(2)))?;
            write!(
                client,
                "GET /w{path} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
            )?;
            let session = page.accept()?;
            assert_eq!(session.is_some(), allowed);
            let mut status = [0; 12];
            client.read_exact(&mut status)?;
            assert_eq!(
                &status,
                if allowed {
                    b"HTTP/1.1 101"
                } else {
                    b"HTTP/1.1 403"
                }
            );
        }
        Ok(())
    }
}
