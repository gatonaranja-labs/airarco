//! Loop back a Windows playback endpoint. With no fixed source, follow the
//! default. A fixed virtual output lets the user route just their music app to
//! AirArco in Windows Volume Mixer. Never switch it to another device.
use std::collections::VecDeque;

const RATE: usize = 44_100;
const CHANNELS: usize = 2;
const TICK_MS: usize = 10;
const BLOCK: usize = RATE * TICK_MS / 1000 * CHANNELS;

#[derive(Default)]
struct Pcm(VecDeque<i16>);

impl Pcm {
    fn append(&mut self, samples: usize, bytes: Option<&[u8]>) {
        if self.0.is_empty() {
            // One packet of headroom for the mixer and thread waking at
            // slightly different times, including after an idle period.
            self.0.resize(BLOCK, 0);
        }
        if let Some(data) = bytes {
            debug_assert_eq!(data.len(), samples * 2);
            self.0.extend(
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(i16::from_le_bytes),
            );
        } else {
            self.0.resize(self.0.len() + samples, 0);
        }
        // Bound latency if the downstream sender stalls.
        let excess = self.0.len().saturating_sub(10 * BLOCK);
        self.0.drain(..excess);
    }

    fn block(&mut self) -> [i16; BLOCK] {
        // Idle render endpoints can return no packets at all. Keep the
        // AirPlay stream clock running even then.
        let mut out = [0; BLOCK];
        let len = BLOCK.min(self.0.len());
        for (dst, sample) in out.iter_mut().zip(self.0.drain(..len)) {
            *dst = sample;
        }
        out
    }
}

// The screen sender and audio sender may share a render endpoint.
// Only the last session may undo a mute applied by AirArco.
#[derive(Default)]
struct Silence {
    users: usize,
    restore: bool,
}

impl Silence {
    fn acquire<E>(&mut self, muted: bool, mute: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
        if !muted {
            mute()?;
            self.restore = true;
        }
        self.users += 1;
        Ok(())
    }

    fn release(&mut self) -> bool {
        self.users -= 1;
        self.users == 0 && std::mem::take(&mut self.restore)
    }
}

#[cfg(windows)]
pub use native::{capture, endpoints, local_level, set_local_level};

#[cfg(windows)]
mod native {
    use super::*;
    use ::windows::{
        Win32::{
            Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
            Foundation::RPC_E_CHANGED_MODE,
            Media::Audio::{
                AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
                AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                DEVICE_STATE_ACTIVE, Endpoints::IAudioEndpointVolume, IAudioCaptureClient,
                IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM,
                WAVEFORMATEX, eMultimedia, eRender,
            },
            System::Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                CoUninitialize, STGM_READ,
            },
        },
        core::Result as WinResult,
    };
    use anyhow::{Context, Result};
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        thread,
        time::{Duration, Instant},
    };

    const TICK: Duration = Duration::from_millis(TICK_MS as u64);
    const RECHECK: Duration = Duration::from_millis(500);
    const RECOVERY: Duration = Duration::from_secs(10);

    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: Only constructed after successful CoInitializeEx on
            // this capture thread. All interfaces are dropped before it.
            unsafe { CoUninitialize() }
        }
    }

    fn enter_com() -> WinResult<Option<Com>> {
        // SAFETY: The caller retains the guard on this thread. A UI thread
        // might already have an STA, which we may use but must not release.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            return Ok(None);
        }
        hr.ok()?;
        Ok(Some(Com))
    }

    fn enumerator() -> WinResult<IMMDeviceEnumerator> {
        // SAFETY: Called with a COM guard on the current thread.
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
    }

    fn default_output() -> WinResult<IMMDevice> {
        // SAFETY: The enumerator is used on its owning thread.
        unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eMultimedia) }
    }

    fn device_id(device: &IMMDevice) -> WinResult<String> {
        // SAFETY: GetId allocates a null-terminated UTF-16 string owned by
        // the caller. The copy is independent of the original COM allocation.
        unsafe {
            let raw = device.GetId()?;
            let id = String::from_utf16_lossy(raw.as_wide());
            CoTaskMemFree(Some(raw.0.cast()));
            Ok(id)
        }
    }

    fn active_outputs() -> WinResult<Vec<(String, IMMDevice)>> {
        // SAFETY: Only active render endpoints are enumerated. A microphone
        // ID or a device removed during enumeration cannot be selected.
        unsafe {
            let list = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let mut outputs = Vec::new();
            for i in 0..list.GetCount()? {
                if let Ok(device) = list.Item(i)
                    && let Ok(id) = device_id(&device)
                {
                    outputs.push((id, device));
                }
            }
            Ok(outputs)
        }
    }

    pub fn endpoints() -> Result<Vec<(String, String)>> {
        let _com = enter_com()?;
        let mut choices = Vec::new();
        for (id, device) in active_outputs()? {
            // SAFETY: Read-only store. The bindings own the returned PROPVARIANT.
            let label = unsafe {
                device
                    .OpenPropertyStore(STGM_READ)
                    .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
                    .map(|value| value.to_string())
            };
            let name = label
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| id.clone());
            choices.push((id, name));
        }
        choices.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        Ok(choices)
    }

    fn endpoint_volume() -> WinResult<IAudioEndpointVolume> {
        // SAFETY: The endpoint is obtained and used in this COM apartment.
        unsafe { default_output()?.Activate(CLSCTX_ALL, None) }
    }

    fn percent(level: f32) -> u8 {
        (level.clamp(0.0, 1.0) * 100.0).round() as u8
    }

    fn scalar(value: u8) -> f32 {
        f32::from(value.min(100)) / 100.0
    }

    /// Query the system slider and mute state without changing either.
    pub fn local_level() -> Result<(u8, bool)> {
        let _com = enter_com()?;
        let output = endpoint_volume()?;
        // SAFETY: Both queries are synchronous and use the current apartment.
        unsafe {
            Ok((
                percent(output.GetMasterVolumeLevelScalar()?),
                output.GetMute()?.as_bool(),
            ))
        }
    }

    /// Change only the requested control. Mute uses 0 for sound and 1 for
    /// silence. Slider updates leave the user's mute selection untouched.
    pub fn set_local_level(mute: bool, value: u8) -> Result<()> {
        let _com = enter_com()?;
        let output = endpoint_volume()?;
        // SAFETY: WASAPI accepts a null event context. Volume is normalized.
        unsafe {
            if mute {
                output.SetMute(value != 0, std::ptr::null())?;
            } else {
                output.SetMasterVolumeLevelScalar(scalar(value), std::ptr::null())?;
            }
        }
        Ok(())
    }

    // Keep every COM interface on its capture thread.
    static MUTED: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, Silence>>,
    > = std::sync::LazyLock::new(Default::default);

    struct Loopback {
        volume: IAudioEndpointVolume,
        endpoint: String,
        // Drop GetService's interface before its parent client.
        reader: IAudioCaptureClient,
        client: IAudioClient,
    }

    impl Drop for Loopback {
        fn drop(&mut self) {
            // SAFETY: A Loopback always owns a started audio client.
            unsafe {
                let _ = self.client.Stop();
                let mut muted = MUTED.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(guard) = muted.get_mut(&self.endpoint) {
                    if guard.release() && self.volume.GetMute().is_ok_and(|m| m.as_bool()) {
                        let _ = self.volume.SetMute(false, std::ptr::null());
                    }
                    if guard.users == 0 {
                        muted.remove(&self.endpoint);
                    }
                }
            }
        }
    }

    fn select<T>(devices: Vec<(String, T)>, wanted: &str) -> Result<(String, T)> {
        devices
            .into_iter()
            .find(|(id, _)| id == wanted)
            .context("La salida seleccionada ya no está disponible.")
    }

    fn output(endpoint: Option<&str>) -> Result<(String, IMMDevice)> {
        if let Some(id) = endpoint {
            return select(active_outputs()?, id);
        }
        let device = default_output()?;
        Ok((device_id(&device)?, device))
    }

    fn format() -> WAVEFORMATEX {
        WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: (RATE * CHANNELS * 2) as u32,
            nBlockAlign: (CHANNELS * 2) as u16,
            wBitsPerSample: 16,
            cbSize: 0,
        }
    }

    impl Loopback {
        fn open(device: IMMDevice, endpoint: String) -> WinResult<Self> {
            // Let WASAPI perform channel mapping and high-quality resampling
            // from the device mix (often 48 kHz floating point) to AirPlay PCM.
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            // SAFETY: The endpoint is a render device on this COM thread.
            // Shared mode uses zero periodicity and a 100 ms capture buffer.
            unsafe {
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    1_000_000,
                    0,
                    &format(),
                    None,
                )?;
                let reader: IAudioCaptureClient = client.GetService()?;
                let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                client.Start()?;
                let mut muted = MUTED.lock().unwrap_or_else(|e| e.into_inner());
                let was_muted = volume.GetMute()?.as_bool();
                muted
                    .entry(endpoint.clone())
                    .or_default()
                    .acquire(was_muted, || volume.SetMute(true, std::ptr::null()))?;
                Ok(Self {
                    volume,
                    endpoint,
                    reader,
                    client,
                })
            }
        }

        fn drain(&self, pcm: &mut Pcm) -> WinResult<()> {
            // SAFETY: GetBuffer provides one packet in the initialized PCM
            // format until ReleaseBuffer on this same thread. A silent packet
            // may have no data pointer. No borrowed data escapes the loop.
            unsafe {
                while self.reader.GetNextPacketSize()? != 0 {
                    let mut data = std::ptr::null_mut();
                    let (mut frames, mut flags) = (0, 0);
                    self.reader
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    if frames == 0 {
                        break;
                    } // AUDCLNT_S_BUFFER_EMPTY
                    if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                        pcm.0.clear();
                    }
                    let samples = frames as usize * CHANNELS;
                    let bytes =
                        if data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                            None
                        } else {
                            Some(std::slice::from_raw_parts(data, samples * 2))
                        };
                    pcm.append(samples, bytes);
                    self.reader.ReleaseBuffer(frames)?;
                }
            }
            Ok(())
        }
    }

    /// Run on a dedicated worker. The callback owns transport errors, which
    /// propagate immediately. Endpoint loss is retried with paced silence.
    pub fn capture(
        stop: &AtomicBool,
        endpoint: Option<&str>,
        mut sink: impl FnMut(&[i16]) -> Result<()>,
    ) -> Result<()> {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let _com = enter_com()?;
        let mut stream: Option<Loopback> = None;
        let mut pcm = Pcm::default();
        let mut next = Instant::now();
        let mut check = next;
        let mut offline = None;
        while !stop.load(Ordering::Acquire) {
            let now = Instant::now();
            let result = (|| -> Result<()> {
                if now >= check {
                    check = now + RECHECK;
                    let (id, device) = output(endpoint)?;
                    if stream.as_ref().is_none_or(|old| old.endpoint != id) {
                        pcm.0.clear();
                        stream = Some(Loopback::open(device, id)?);
                    }
                }
                if let Some(active) = &stream {
                    active.drain(&mut pcm)?;
                }
                Ok(())
            })();
            if let Err(error) = result {
                stream = None;
                pcm.0.clear();
                check = now + RECHECK;
                if now.duration_since(*offline.get_or_insert(now)) >= RECOVERY {
                    return Err(error)
                        .context("No se pudo capturar la salida de audio de Windows.");
                }
            } else if stream.is_some() {
                offline = None;
            }
            if stop.load(Ordering::Acquire) {
                break;
            }
            sink(&pcm.block())?;
            next += TICK;
            let now = Instant::now();
            if now.saturating_duration_since(next) > Duration::from_millis(100) {
                // Avoid a burst of stale audio on resume or a blocked sender.
                pcm.0.clear();
                next = now + TICK;
            }
            thread::sleep(next.saturating_duration_since(now));
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn endpoint_slider_is_bounded_and_round_trips() {
            for n in 0..=100 {
                assert_eq!(percent(scalar(n)), n);
            }
            assert_eq!(percent(-0.5), 0);
            assert_eq!(percent(1.2), 100);
            assert_eq!(scalar(255), 1.0);
        }

        #[test]
        fn wave_format_requests_airplay_pcm() {
            let f = format();
            let fields = (
                f.wFormatTag,
                f.nChannels,
                f.nSamplesPerSec,
                f.nAvgBytesPerSec,
                f.nBlockAlign,
                f.wBitsPerSample,
                f.cbSize,
            );
            assert_eq!(fields, (1, 2, 44_100, 176_400, 4, 16, 0));
        }

        #[test]
        fn a_missing_explicit_output_cannot_switch_to_another_device() {
            let devices = vec![("speakers".to_owned(), 1), ("virtual".to_owned(), 2)];
            assert_eq!(select(devices.clone(), "virtual").unwrap().1, 2);
            assert!(select(devices.clone(), "unknown").is_err());
            assert!(select(devices, "").is_err());
        }

        #[test]
        fn cancelled_before_start_never_opens_an_endpoint() {
            capture(&AtomicBool::new(true), None, |_| panic!("cancelled")).unwrap();
            capture(&AtomicBool::new(true), Some("fixed"), |_| {
                panic!("cancelled")
            })
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_only_our_own_mute_after_the_last_capture() {
        let mut s = Silence::default();
        s.acquire(false, || Ok::<(), ()>(())).unwrap();
        s.acquire::<()>(true, || panic!("already muted")).unwrap();
        assert!(!s.release());
        assert!(s.release());
        s.acquire::<()>(true, || panic!("user mute")).unwrap();
        assert!(!s.release());
        assert!(s.acquire(false, || Err(())).is_err());
        assert_eq!(s.users, 0);
        assert!(!s.restore);
    }

    #[test]
    fn pcm_is_signed_stereo_little_endian_across_packets() {
        let mut pcm = Pcm::default();
        pcm.append(2, Some(&[0, 128, 255, 127]));
        pcm.append(2, Some(&[255, 255, 1, 0]));
        assert_eq!(pcm.block(), [0; BLOCK]);
        let frames = pcm.block();
        assert_eq!(&frames[..4], &[i16::MIN, i16::MAX, -1, 1]);
        assert!(frames[4..].iter().all(|s| *s == 0));
    }

    #[test]
    fn idle_and_silent_packets_keep_the_clock_running() {
        let mut pcm = Pcm::default();
        assert_eq!(pcm.block().len() * 100, RATE * CHANNELS);
        pcm.append(BLOCK, None);
        pcm.append(2, Some(&[1, 0, 2, 0]));
        assert_eq!(pcm.block(), [0; BLOCK]);
        assert_eq!(pcm.block(), [0; BLOCK]);
        assert_eq!(&pcm.block()[..2], &[1, 2]);
        assert_eq!(pcm.block(), [0; BLOCK]);
    }

    #[test]
    fn backlog_drops_old_audio_in_whole_stereo_frames() {
        let mut pcm = Pcm::default();
        pcm.append(BLOCK * 10, None);
        pcm.append(2, Some(&[1, 0, 2, 0]));
        assert_eq!(pcm.0.len(), BLOCK * 10);
        for _ in 0..9 {
            assert_eq!(pcm.block(), [0; BLOCK]);
        }
        assert_eq!(&pcm.block()[BLOCK - 2..], &[1, 2]);
    }
}
