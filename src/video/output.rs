//! Explicitly selected desktop playback mix. Never fall back to an input device.
use anyhow::{Result, bail};
use cidermill_airplay::NtpTimestamp;
#[cfg(windows)]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// 10 ms, 44.1 kHz, signed stereo. Keep the capture clock independent of
// WebSocket traffic (a static screen may produce no new video frames).
const SAMPLES: usize = 441 * 2;
type Block = (NtpTimestamp, [i16; SAMPLES]);

pub(super) struct Output {
    blocks: Receiver<Block>,
    last: Instant,
    worker: Option<JoinHandle<()>>,
    #[cfg(target_os = "linux")]
    child: std::process::Child,
    #[cfg(target_os = "linux")]
    _route: crate::audio::CastRoute,
    #[cfg(windows)]
    stop: Arc<AtomicBool>,
}

fn deliver(tx: &SyncSender<Block>, block: [i16; SAMPLES]) -> bool {
    let start = NtpTimestamp::now().wrapping_add_secs_f64(-0.010);
    // Never allow a stalled receiver to accumulate or replay stale audio.
    tx.try_send((start, block)).is_ok()
}

impl Output {
    pub(super) fn open() -> Result<Self> {
        let (tx, blocks) = mpsc::sync_channel(30);
        #[cfg(target_os = "linux")]
        let route = crate::audio::CastRoute::open()?;
        #[cfg(target_os = "linux")]
        let (child, worker) = {
            use anyhow::Context;
            use std::{
                io::Read,
                process::{Command, Stdio},
            };
            let mut child = Command::new("parec")
                .args([
                    &format!("--device={}", route.monitor()),
                    "--raw",
                    "--format=s16le",
                    "--rate=44100",
                    "--channels=2",
                    "--latency-msec=20",
                    "--client-name=AirArco",
                    "--stream-name=Audio de pantalla",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()
                .context(
                    "No se pudo iniciar parec. Comprueba las herramientas de audio en Ajustes.",
                )?;
            let mut out = child.stdout.take().expect("piped parec");
            let worker = thread::spawn(move || {
                let mut raw = [0; SAMPLES * 2];
                while out.read_exact(&mut raw).is_ok() {
                    let pcm =
                        std::array::from_fn(|i| i16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]]));
                    if !deliver(&tx, pcm) {
                        break;
                    }
                }
            });
            (child, worker)
        };
        #[cfg(windows)]
        let (stop, worker) = {
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let worker = thread::spawn(move || {
                let _ = crate::windows_capture::capture(&flag, None, |pcm| {
                    anyhow::ensure!(deliver(&tx, pcm.try_into()?));
                    Ok(())
                });
            });
            (stop, worker)
        };
        Ok(Self {
            blocks,
            last: Instant::now(),
            worker: Some(worker),
            #[cfg(target_os = "linux")]
            child,
            #[cfg(target_os = "linux")]
            _route: route,
            #[cfg(windows)]
            stop,
        })
    }

    pub(super) fn next(&mut self) -> Result<Option<Block>> {
        match self.blocks.try_recv() {
            Ok(block) => {
                self.last = Instant::now();
                Ok(Some(block))
            }
            Err(TryRecvError::Empty) if self.last.elapsed() < Duration::from_secs(3) => Ok(None),
            _ => bail!("Se perdió la salida de audio del equipo."),
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        #[cfg(windows)]
        self.stop.store(true, Ordering::Release);
        #[cfg(target_os = "linux")]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Send the current mix to a paired display with no OS audio sink.
/// Keep the capture blocks and the receiver's ALAC packet boundaries independent.
pub(super) struct AudioOnly {
    session: crate::sender::Session,
    timeline: cidermill_airplay::audio::SendTimeline,
    partial: [i32; crate::sender::SAMPLES],
    used: usize,
}

impl AudioOnly {
    pub(super) fn connect(
        addr: std::net::SocketAddr,
        channel: cidermill_airplay::ControlChannel,
    ) -> Result<Self> {
        use crate::sender::{self, Session, Target};
        let base = sender::origin();
        let session = Session::connect(Target { addr, modern: true }, base, Some(channel))?;
        Ok(Self {
            session,
            timeline: sender::timeline(base),
            partial: [0; sender::SAMPLES],
            used: 0,
        })
    }
    pub(super) fn push(&mut self, block: &[i16]) -> Result<()> {
        for sample in block {
            self.partial[self.used] = i32::from(*sample);
            self.used += 1;
            if self.used == self.partial.len() {
                self.session.send(self.timeline, &self.partial)?;
                self.used = 0;
            }
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::config::run;
    fn private_server() -> Result<()> {
        let root = std::env::var("XDG_RUNTIME_DIR")?;
        assert_eq!(
            std::env::var("PULSE_SERVER")?,
            format!("unix:{root}/pulse/native")
        );
        assert_eq!(std::env::var("AIRARCO_TEST_MONITOR")?, root);
        Ok(())
    }

    #[test]
    #[ignore = "requires the private audio server in tests/virtual.sh"]
    fn cast_stop_respects_external_output() -> Result<()> {
        private_server()?;
        let previous = run("pactl", &["get-default-sink"])?;
        let other = std::env::var("AIRARCO_TEST_OTHER")?;
        // Stop must respect an explicit change made outside AirArco.
        {
            let route = crate::audio::CastRoute::open()?;
            assert!(crate::audio::CastRoute::open().is_err());
            run("pactl", &["set-default-sink", &other])?;
            drop(route);
            assert_eq!(run("pactl", &["get-default-sink"])?, other);
            run("pactl", &["set-default-sink", &previous])?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the private audio server in tests/virtual.sh"]
    fn output_monitor_captures_only_the_test_sink() -> Result<()> {
        private_server()?;
        let mut output = Output::open()?;
        let sink = run("pactl", &["get-default-sink"])?;
        assert!(sink.starts_with("airarco_cast_"));
        let sinks: Vec<serde_json::Value> =
            serde_json::from_str(&run("pactl", &["-f", "json", "list", "sinks"])?)?;
        let id = &sinks.iter().find(|s| s["name"] == sink).unwrap()["index"];
        let streams: Vec<serde_json::Value> =
            serde_json::from_str(&run("pactl", &["-f", "json", "list", "sink-inputs"])?)?;
        assert!(
            !streams.is_empty() && streams.iter().all(|s| s["sink"] == *id),
            "Playback must leave the PC output"
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some((_, block)) = output.next()? {
                if block.iter().any(|&s| s.abs_diff(0) > 60) {
                    return Ok(());
                }
            } else {
                thread::sleep(Duration::from_millis(5));
            }
        }
        bail!("No se recibió el audio de prueba.")
    }
}
