//! Stream compressed H.264 unchanged. Decode just the soundtrack to stereo
//! PCM for AirPlay's realtime ALAC stream. No process or full-file buffer.
use super::{Controller, Input, mirror::Mirror};
use anyhow::{Context, Result, ensure};
use cidermill_airplay::{
    ControlChannel, NtpTimestamp,
    mirror::{AvcConfig, MAX_FRAME_BYTES, avc::split_avcc},
};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    net::SocketAddr,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use symphonia::core::{
    codecs::{
        audio::{AudioDecoder, well_known::CODEC_ID_AAC},
        video::well_known::{CODEC_ID_H264, extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG},
    },
    formats::{FormatReader, TrackType, probe::Hint},
    io::{MediaSource, MediaSourceStream},
    units::TimeBase,
};

// Seekable HTTP input for MP4 files whose index is at the end. Keep the
// current connection while reading forward and reconnect only on a seek.
struct Remote {
    agent: ureq::Agent,
    url: String,
    reader: Option<Mutex<ureq::BodyReader<'static>>>,
    offset: u64,
    length: Option<u64>,
    seekable: bool,
}
impl Remote {
    fn open(url: String) -> Result<Self> {
        let timeout = Some(Duration::from_secs(6));
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_per_read(timeout)
            .timeout_connect(timeout)
            .timeout_resolve(timeout)
            .timeout_recv_response(timeout)
            .max_redirects(4)
            .build()
            .into();
        let response = agent
            .get(&url)
            .header("Range", "bytes=0-")
            .call()
            .map_err(|_| anyhow::anyhow!("No se pudo abrir el enlace."))?;
        let length = response
            .headers()
            .get("content-length")
            .and_then(|h| h.to_str().ok()?.parse().ok());
        let seekable = response.status() == 206 && length.is_some();
        Ok(Self {
            agent,
            url,
            reader: Some(Mutex::new(response.into_body().into_reader())),
            offset: 0,
            length,
            seekable,
        })
    }
}
impl Read for Remote {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.length.is_some_and(|len| self.offset >= len) {
            return Ok(0);
        }
        if self.reader.is_none() {
            let response = self
                .agent
                .get(&self.url)
                .header("Range", format!("bytes={}-", self.offset))
                .call()
                .map_err(|_| io::Error::other("No se pudo leer el enlace."))?;
            if response.status() != 206
                || !response
                    .headers()
                    .get("content-range")
                    .and_then(|s| s.to_str().ok())
                    .is_some_and(|s| s.starts_with(&format!("bytes {}-", self.offset)))
            {
                return Err(io::Error::other("El servidor rechazó la búsqueda."));
            }
            self.reader = Some(Mutex::new(response.into_body().into_reader()));
        }
        let count = self
            .reader
            .as_mut()
            .unwrap()
            .get_mut()
            .map_err(|_| io::Error::other("stream closed"))?
            .read(buf)?;
        self.offset += count as u64;
        Ok(count)
    }
}
impl Seek for Remote {
    fn seek(&mut self, seek: SeekFrom) -> io::Result<u64> {
        let offset = match seek {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.offset.checked_add_signed(n),
            SeekFrom::End(n) => self.length.and_then(|len| len.checked_add_signed(n)),
        }
        .ok_or_else(|| io::Error::other("Posición no válida."))?;
        if offset != self.offset {
            if !self.seekable {
                return Err(io::ErrorKind::Unsupported.into());
            }
            self.offset = offset;
            self.reader = None;
        }
        Ok(offset)
    }
}
impl MediaSource for Remote {
    fn byte_len(&self) -> Option<u64> {
        self.length
    }
    fn is_seekable(&self) -> bool {
        self.seekable
    }
}

struct Soundtrack {
    id: u32,
    time: TimeBase,
    decoder: Box<dyn AudioDecoder>,
    resampler: Stereo,
    skip: usize,
    offset: f64,
}

// Preserve fractional phase between decode packets. Downmix mono by
// duplication and map the left/right front channels of multichannel input.
#[derive(Default)]
struct Stereo {
    previous: Option<[i16; 2]>,
    phase: u32,
}
impl Stereo {
    fn convert(&mut self, samples: &[i16], rate: u32, channels: usize) -> Result<Vec<i16>> {
        ensure!((8000..=384000).contains(&rate) && (1..=32).contains(&channels));
        let mut pcm = Vec::with_capacity(samples.len() / channels * 2);
        for frame in samples.chunks_exact(channels) {
            let current = [frame[0], frame[1.min(channels - 1)]];
            let Some(old) = self.previous.replace(current) else {
                continue;
            };
            while self.phase < 44100 {
                for (a, b) in old.into_iter().zip(current) {
                    let delta = i64::from(b) - i64::from(a);
                    pcm.push((i64::from(a) + delta * i64::from(self.phase) / 44100) as i16);
                }
                self.phase += rate;
            }
            self.phase -= 44100;
        }
        Ok(pcm)
    }
}
pub struct Movie {
    format: Box<dyn FormatReader>,
    video: u32,
    time: TimeBase,
    config: Vec<u8>,
    sound: Option<Soundtrack>,
}
pub enum Frame {
    Video(Vec<u8>),
    Audio(Vec<i16>),
}
impl Movie {
    pub fn open(input: Input) -> Result<Self> {
        let source: Box<dyn MediaSource> = match input {
            Input::File(path) => Box::new(File::open(path)?),
            Input::Url(url) => Box::new(Remote::open(url)?),
        };
        let stream = MediaSourceStream::new(source, Default::default());
        let format = symphonia::default::get_probe()
            .probe(&Hint::new(), stream, Default::default(), Default::default())
            .context("Usa un vídeo MP4 H.264 o un enlace directo compatible.")?;
        let video = format
            .default_track(TrackType::Video)
            .context("No hay vídeo en este archivo.")?;
        let params = video
            .codec_params
            .as_ref()
            .and_then(|p| p.video())
            .context("Vídeo no compatible.")?;
        ensure!(
            params.codec == CODEC_ID_H264,
            "Esta pantalla requiere un vídeo H.264."
        );
        let description = params
            .extra_data
            .iter()
            .find(|p| p.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG)
            .context("Falta la configuración AVC.")?;
        let config = AvcConfig::parse(&description.data)?.annex_b();
        let time = video.time_base.context("Falta el reloj de vídeo.")?;
        let video = video.id;
        let sound = if let Some(track) = format.default_track(TrackType::Audio) {
            let params = track
                .codec_params
                .as_ref()
                .and_then(|p| p.audio())
                .context("Audio no compatible.")?;
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(params, &Default::default())
                .context("Usa una pista de audio AAC, ALAC o MP3.")?;
            // Symphonia 0.6 reports unedited MP4 track lengths. Account for
            // a single AAC priming frame only when the container corroborates
            // its full length. Preserve intentional differences in duration.
            let track_time = track.time_base.context("Falta el reloj de audio.")?;
            let rate = f64::from(params.sample_rate.unwrap_or(0));
            let info = format.media_info();
            let duration = info
                .time_base
                .zip(info.duration)
                .and_then(|(b, d)| b.calc_duration(d));
            let audio_duration = track.duration.and_then(|d| track_time.calc_duration(d));
            let priming = params.codec == CODEC_ID_AAC
                && rate > 0.
                && track.delay.is_none()
                && audio_duration.zip(duration).is_some_and(|(a, m)| {
                    let expected = m.as_secs_f64() * rate + 1024.;
                    let actual = a.as_secs_f64() * rate;
                    // Some muxers round the last AAC packet up to 1024 frames.
                    (actual - expected).abs() < 1.
                        || (actual - (expected / 1024.).ceil() * 1024.).abs() < 1.
                });
            let skip = if priming { 1024 } else { 0 };
            Some(Soundtrack {
                skip,
                offset: if priming { 1024. / rate } else { 0. },
                id: track.id,
                time: track_time,
                decoder,
                resampler: Stereo::default(),
            })
        } else {
            None
        };
        Ok(Self {
            format,
            video,
            time,
            config,
            sound,
        })
    }

    pub fn next(&mut self) -> Result<Option<(Duration, Frame)>> {
        while let Some(p) = self.format.next_packet()? {
            let mut correction = 0.;
            let (base, frame) = if p.track_id == self.video {
                ensure!(
                    p.data.len() <= MAX_FRAME_BYTES as usize,
                    "Fotograma demasiado grande."
                );
                let nals = split_avcc(&p.data)?;
                let mut annex = Vec::with_capacity(self.config.len() + p.data.len());
                if nals.iter().any(|n| n[0] & 31 == 5) {
                    annex.extend_from_slice(&self.config);
                }
                for nal in nals {
                    annex.extend_from_slice(&[0, 0, 0, 1]);
                    annex.extend_from_slice(nal);
                }
                (self.time, Frame::Video(annex))
            } else if let Some(audio) = &mut self.sound
                && p.track_id == audio.id
            {
                let buf = audio.decoder.decode(&p)?;
                let mut samples = vec![0i16; buf.samples_interleaved()];
                buf.copy_to_slice_interleaved(&mut samples);
                let channels = buf.spec().channels().count();
                ensure!(channels > 0);
                let skip = audio.skip.min(samples.len() / channels);
                audio.skip -= skip;
                if skip * channels == samples.len() {
                    continue;
                }
                correction = audio.offset - skip as f64 / f64::from(buf.spec().rate());
                let pcm = audio.resampler.convert(
                    &samples[skip * channels..],
                    buf.spec().rate(),
                    buf.spec().channels().count(),
                )?;
                (audio.time, Frame::Audio(pcm))
            } else {
                continue;
            };
            let seconds = (base
                .calc_time(p.pts)
                .context("Marca de tiempo no válida.")?
                .as_secs_f64()
                - correction)
                .max(0.);
            ensure!(seconds < 7. * 86400., "Duración no válida.");
            return Ok(Some((Duration::from_secs_f64(seconds), frame)));
        }
        Ok(None)
    }

    pub fn send(
        mut self,
        ctl: &Controller,
        channel: ControlChannel,
        peer: SocketAddr,
    ) -> Result<()> {
        let mut mirror = Mirror::open(channel, peer, self.sound.is_some())?;
        let mut start = None;
        let mut frames = 0;
        let mut last_second = None;
        while !ctl.cancelled() {
            let Some((time, frame)) = self.next()? else {
                break;
            };
            let (offset, clock, origin) =
                *start.get_or_insert_with(|| (time, Instant::now(), NtpTimestamp::now()));
            let elapsed = time.saturating_sub(offset);
            ensure!(
                elapsed.saturating_sub(clock.elapsed()) < Duration::from_secs(30),
                "Salto de tiempo no válido."
            );
            while clock.elapsed() < elapsed {
                if ctl.cancelled() {
                    return Ok(());
                }
                mirror.tick()?;
                thread::sleep(
                    elapsed
                        .saturating_sub(clock.elapsed())
                        .min(Duration::from_millis(40)),
                );
            }
            mirror.tick()?;
            match frame {
                Frame::Video(data) => {
                    mirror.picture(&data, origin.wrapping_add(elapsed))?;
                    let sec = elapsed.as_secs();
                    if last_second.is_none_or(|t| sec > t) {
                        let tracks = if self.sound.is_some() {
                            "Vídeo y audio"
                        } else {
                            "Solo vídeo"
                        };
                        ctl.progress(&format!("{tracks} · {}:{:02}", sec / 60, sec % 60));
                        last_second = Some(sec);
                    }
                    frames += 1;
                }
                Frame::Audio(pcm) => mirror.audio(&pcm, origin.wrapping_add(elapsed))?,
            }
        }
        if !ctl.cancelled() {
            ensure!(frames > 0, "El archivo no contiene fotogramas.");
            mirror.finish_audio()?;
            for _ in 0..7 {
                if ctl.cancelled() {
                    break;
                }
                thread::sleep(Duration::from_millis(45));
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resamples_across_packet_boundaries() {
        let mut converter = Stereo::default();
        let mut out = Vec::new();
        for _ in 0..100 {
            out.extend(converter.convert(&[42; 480], 48000, 1).unwrap());
        }
        assert_eq!(out.len(), 88200);
        assert!(out.iter().all(|&n| n == 42));
        assert!(converter.convert(&[0; 4], 0, 2).is_err());
    }
}
