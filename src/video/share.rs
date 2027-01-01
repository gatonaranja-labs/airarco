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
                .max_frame_size(Some(4194305))
                .max_message_size(Some(4194305));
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
    let mut mirror = None;
    let mut setup = Some(connect);
    let handshake = Instant::now();
    while !ctl.cancelled() {
        if let Some(s) = &mut mirror {
            Mirror::tick(s)?;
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
                if setup.is_some() && matches!(mode.as_str(), "video" | "stereo") =>
            {
                let channel = setup.take().unwrap()()?;
                mirror = Some(Mirror::open(channel, peer, mode == "stereo")?);
                ws.send(Message::text("ready"))?;
                ctl.progress("Compartiendo pantalla");
            }
            Ok(Message::Binary(bytes)) => {
                let session = mirror.as_mut().context("Sesión de captura no iniciada.")?;
                match bytes.split_first() {
                    Some((1, frame)) => session.picture(
                        frame,
                        NtpTimestamp::now().wrapping_add(Duration::from_millis(250)),
                    )?,
                    Some((2, raw)) if raw.len() <= 65536 && raw.len().is_multiple_of(4) => {
                        let pcm = raw
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .copied()
                            .map(i16::from_le_bytes)
                            .collect::<Vec<_>>();
                        session.audio(&pcm)?;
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
    let _ = ws.close(None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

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
