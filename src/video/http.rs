//! One opened file, one receiver and a new capability URL per session.
//! Never turn a URL from the network into a filesystem path.
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    net::{IpAddr, TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub fn token() -> Result<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("No se pudo preparar la sesión."))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn headers(socket: &mut TcpStream) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut buf = [0u8; 2048];
    loop {
        let n = socket.read(&mut buf)?;
        ensure!(
            n > 0 && data.len() + n <= 16384 && Instant::now() <= deadline,
            "Solicitud HTTP inválida."
        );
        data.extend_from_slice(&buf[..n]);
        if data.windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(data);
        }
    }
}

// Byte intervals are half-open internally. AV players often start with a
// short range probe, then seek to the end for the index before reading data.
fn interval(header: &str, len: u64) -> Option<(u64, u64)> {
    let (start, end) = header.trim().strip_prefix("bytes=")?.split_once('-')?;
    let number = |s: &str| {
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    let (start, end) = if start.is_empty() {
        (len.saturating_sub(number(end)?), len)
    } else {
        (
            number(start)?,
            if end.is_empty() {
                len
            } else {
                number(end)?.saturating_add(1).min(len)
            },
        )
    };
    (start < end).then_some((start, end))
}

struct Resource {
    path: String,
    mime: &'static str,
    file: Mutex<File>,
    len: u64,
    stop: AtomicBool,
}
impl Resource {
    fn handle(&self, mut socket: TcpStream) -> Result<()> {
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let buf = headers(&mut socket)?;
        let mut slots = [httparse::EMPTY_HEADER; 64];
        let mut req = httparse::Request::new(&mut slots);
        ensure!(req.parse(&buf)?.is_complete());
        if req.path != Some(&self.path) || !matches!(req.method, Some("GET" | "HEAD")) {
            socket.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
            return Ok(());
        }
        let len = self.len;
        let mut ranges = req
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case("range"));
        let (start, end) = if let Some(h) = ranges.next() {
            let range = std::str::from_utf8(h.value)
                .ok()
                .and_then(|s| interval(s, len));
            let Some((a, b)) = range.filter(|_| ranges.next().is_none()) else {
                write!(
                    socket,
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )?;
                return Ok(());
            };
            write!(
                socket,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{}/{len}\r\n",
                b - 1
            )?;
            (a, b)
        } else {
            socket.write_all(b"HTTP/1.1 200 OK\r\n")?;
            (0, len)
        };
        write!(
            socket,
            "Content-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            self.mime,
            end - start
        )?;
        if req.method == Some("HEAD") {
            return Ok(());
        }
        let mut buffer = vec![0u8; 64 * 1024];
        let mut pos = start;
        while pos < end && !self.stop.load(Ordering::Acquire) {
            let n = (end - pos).min(buffer.len() as u64) as usize;
            {
                let mut file = self
                    .file
                    .lock()
                    .map_err(|_| io::Error::other("file closed"))?;
                file.seek(SeekFrom::Start(pos))?;
                file.read_exact(&mut buffer[..n])?;
            }
            socket.write_all(&buffer[..n])?;
            pos += n as u64;
        }
        Ok(())
    }
}

pub struct Relay {
    pub url: String,
    resource: Arc<Resource>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Relay {
    pub fn open(file: &Path, local: IpAddr, peer: IpAddr) -> Result<Self> {
        let (ext, mime) = match file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_lowercase()
            .as_str()
        {
            "webm" => ("webm", "video/webm"),
            "mov" => ("mov", "video/quicktime"),
            "mkv" => ("mkv", "video/x-matroska"),
            "avi" => ("avi", "video/x-msvideo"),
            "ts" => ("ts", "video/mp2t"),
            "m3u8" => anyhow::bail!("Para HLS, usa la URL de la lista de reproducción."),
            _ => ("mp4", "video/mp4"),
        };
        let file = File::open(file)?;
        let meta = file.metadata()?;
        ensure!(meta.is_file() && meta.len() > 0, "El archivo está vacío.");
        let listener = TcpListener::bind((local, 0)).context("No se pudo compartir el archivo.")?;
        listener.set_nonblocking(true)?;
        let path = format!("/{}/clip.{ext}", token()?);
        let url = format!("http://{}{path}", listener.local_addr()?);
        let resource = Arc::new(Resource {
            path,
            mime,
            file: Mutex::new(file),
            len: meta.len(),
            stop: AtomicBool::new(false),
        });
        let host = resource.clone();
        let worker = thread::spawn(move || {
            let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();
            while !host.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((socket, addr)) => {
                        workers.retain(|job| !job.is_finished());
                        if addr.ip() == peer && workers.len() < 6 {
                            let entry = host.clone();
                            workers.push(thread::spawn(move || {
                                let _ = entry.handle(socket);
                            }));
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(15))
                    }
                    Err(_) => break,
                }
            }
            for job in workers {
                let _ = job.join();
            }
        });
        Ok(Self {
            url,
            resource,
            worker: Some(worker),
        })
    }
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.resource.stop.store(true, Ordering::Release);
        if let Some(job) = self.worker.take() {
            let _ = job.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn range_and_path_are_bound_to_one_session() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"0123456789").unwrap();
        let ip = "127.0.0.1".parse().unwrap();
        let host = Relay::open(file.path(), ip, ip).unwrap();
        let url = url::Url::parse(&host.url).unwrap();
        let addr = (ip, url.port().unwrap());
        let fetch = |verb: &str, path: &str, range: &str| {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            write!(
                s,
                "{verb} {path} HTTP/1.1\r\nHost: localhost\r\n{range}\r\n"
            )
            .unwrap();
            let mut response = String::new();
            s.read_to_string(&mut response).unwrap();
            response
        };
        assert!(fetch("GET", url.path(), "Range: bytes=3-6\r\n").ends_with("\r\n\r\n3456"));
        assert!(fetch("GET", url.path(), "Range: bytes=-2\r\n").ends_with("\r\n\r\n89"));
        assert!(fetch("GET", url.path(), "Range: bytes=10-\r\n").contains("416 "));
        assert!(fetch("HEAD", url.path(), "").ends_with("\r\n\r\n"));
        assert!(fetch("GET", "/other", "").contains("404 "));
        drop(host);
        assert!(TcpStream::connect(addr).is_err());
    }
    #[test]
    fn bad_and_overflowing_ranges_are_safe() {
        for bad in [
            "bytes=-0",
            "bytes=4-1",
            "bytes=0-1,4-5",
            "bytes=99-",
            "bytes=+1-",
            "x=0-",
        ] {
            assert_eq!(interval(bad, 20), None);
        }
        assert_eq!(interval("bytes=8-18446744073709551615", 10), Some((8, 10)));
    }
}
