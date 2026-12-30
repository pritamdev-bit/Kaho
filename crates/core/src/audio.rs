//! Microphone capture, resampling to 16 kHz mono and WAV writing.
//!
//! Used by the Phase 0a recorder now and as the foundation for the app's audio capture.
//! Real-time rules (see `research/plan-review.md` §3): the cpal callback only converts and
//! pushes into a pre-allocated bounded buffer; no resampling, logging or blocking inside it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use serde::Serialize;
use thiserror::Error;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("no input device available")]
    NoInputDevice,
    #[error("input device matching `{0}` not found")]
    DeviceNotFound(String),
    #[error("audio device error: {0}")]
    Cpal(String),
    #[error("unsupported sample format: {0}")]
    UnsupportedFormat(String),
    #[error("resampling failed: {0}")]
    Resample(String),
    #[error("recording failed: {0}")]
    Stream(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("WAV error: {0}")]
    Wav(String),
}

impl From<cpal::Error> for AudioError {
    fn from(e: cpal::Error) -> Self {
        AudioError::Cpal(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CaptureDeviceInfo {
    /// Stable backend device id (cpal `DeviceId`, e.g. `wasapi:{0.0.1.00000000}.{...}`).
    /// Empty when the backend could not provide one.
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: String,
}

/// List available input devices with their default configuration.
pub fn list_input_devices() -> Result<Vec<CaptureDeviceInfo>, AudioError> {
    let host = cpal::default_host();
    let default_id = host
        .default_input_device()
        .and_then(|d| d.id().ok().map(|id| id.to_string()));
    let default_name = host.default_input_device().map(|d| d.to_string());
    let mut out = Vec::new();
    let devices = host
        .input_devices()
        .map_err(|e| AudioError::Cpal(e.to_string()))?;
    for device in devices {
        let name = device.to_string();
        let id = device.id().map(|i| i.to_string()).unwrap_or_default();
        let (sample_rate, channels, sample_format) = match device.default_input_config() {
            Ok(cfg) => (
                cfg.sample_rate(),
                cfg.channels(),
                cfg.sample_format().to_string(),
            ),
            Err(_) => (0, 0, "unknown".to_string()),
        };
        let is_default = if id.is_empty() || default_id.as_deref().is_none() {
            default_name.as_deref() == Some(name.as_str())
        } else {
            default_id.as_deref() == Some(id.as_str())
        };
        out.push(CaptureDeviceInfo {
            id,
            name,
            is_default,
            sample_rate,
            channels,
            sample_format,
        });
    }
    Ok(out)
}

/// Pick the best device index for a saved selector. Selectors can be:
/// - a stable cpal device id (`wasapi:{...}`, `alsa:...`) - exact match wins;
/// - a legacy/display name - exact (case-insensitive) match wins;
/// - a partial name (CLI convenience) - first substring match.
///
/// Keeping the rules in one pure function makes duplicate names and substring collisions
/// deterministic and unit-testable.
fn best_device_match(devices: &[(String, String)], selector: &str) -> Option<usize> {
    let selector = selector.trim();
    if selector.is_empty() {
        return None;
    }
    if let Some(idx) = devices
        .iter()
        .position(|(id, _)| !id.is_empty() && id == selector)
    {
        return Some(idx);
    }
    if let Some(idx) = devices
        .iter()
        .position(|(_, name)| name.eq_ignore_ascii_case(selector))
    {
        return Some(idx);
    }
    let needle = selector.to_lowercase();
    devices
        .iter()
        .position(|(_, name)| name.to_lowercase().contains(&needle))
}

/// Resolve a saved device selector to an input device, or `None` if no device matches.
fn resolve_input_device(selector: &str) -> Option<cpal::Device> {
    let host = cpal::default_host();
    let candidates: Vec<cpal::Device> = host.input_devices().ok()?.collect();
    let descriptors: Vec<(String, String)> = candidates
        .iter()
        .map(|d| {
            (
                d.id().map(|i| i.to_string()).unwrap_or_default(),
                d.to_string(),
            )
        })
        .collect();
    let index = best_device_match(&descriptors, selector)?;
    candidates.into_iter().nth(index)
}

#[derive(Debug, Clone)]
pub struct RecordedAudio {
    /// 16 kHz mono `f32` samples in `[-1, 1]`.
    pub samples: Vec<f32>,
    pub device_name: String,
    pub device_rate: u32,
    pub device_channels: u16,
    pub duration_s: f64,
}

/// Record from the default input device (or the first device whose name contains `device_name`)
/// for a fixed number of seconds. The raw capture buffer is capped at `max_seconds` at the
/// device rate; downmix happens in the callback and resampling happens after capture stops.
/// An open microphone capture. Used for push-to-talk (start on key press, stop on release)
/// and by [`record_fixed`]. The stream is capped at `max_seconds` at the device rate.
///
/// A recorder can be kept open between dictations ("warm"): call [`Recorder::open_paused`],
/// then [`Recorder::begin`] / [`Recorder::end`] for each utterance. This avoids the ~1 s
/// Bluetooth/WASAPI stream startup latency on every push-to-talk press.
pub struct Recorder {
    stream: Option<cpal::Stream>,
    buffer: Arc<Mutex<Vec<f32>>>,
    error: Arc<Mutex<Option<String>>>,
    done: Arc<AtomicBool>,
    capturing: Arc<AtomicBool>,
    captured: Arc<AtomicUsize>,
    started: Instant,
    last_callback_ms: Arc<AtomicU64>,
    device_name: String,
    device_rate: u32,
    device_channels: u16,
}

impl Recorder {
    /// Open the input stream and start capturing immediately.
    pub fn start(device_name: Option<&str>, max_seconds: f32) -> Result<Self, AudioError> {
        Self::open(device_name, max_seconds, true)
    }

    /// Open the input stream but discard audio until [`Recorder::begin`] is called.
    pub fn open_paused(device_name: Option<&str>, max_seconds: f32) -> Result<Self, AudioError> {
        Self::open(device_name, max_seconds, false)
    }

    fn open(
        device_name: Option<&str>,
        max_seconds: f32,
        capturing: bool,
    ) -> Result<Self, AudioError> {
        let max_seconds = max_seconds.max(0.5);
        let host = cpal::default_host();
        let device = match device_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(selector) => resolve_input_device(selector)
                .ok_or_else(|| AudioError::DeviceNotFound(selector.to_string()))?,
            None => host
                .default_input_device()
                .ok_or(AudioError::NoInputDevice)?,
        };

        let device_name = device.to_string();
        let supported = device.default_input_config()?;
        let sample_format = supported.sample_format();
        let device_rate = supported.sample_rate();
        let device_channels = supported.channels();
        let config: StreamConfig = supported.config();

        let max_samples = (max_seconds * device_rate as f32).ceil() as usize;
        let buffer: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::with_capacity(
            (max_seconds * device_rate as f32).min(1_000_000.0) as usize,
        )));
        let error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let done = Arc::new(AtomicBool::new(false));
        let capturing = Arc::new(AtomicBool::new(capturing));
        let captured = Arc::new(AtomicUsize::new(0));
        let started = Instant::now();
        let last_callback_ms = Arc::new(AtomicU64::new(0));

        let stream = build_stream(
            &device,
            config,
            sample_format,
            buffer.clone(),
            error.clone(),
            max_samples,
            done.clone(),
            capturing.clone(),
            captured.clone(),
            started,
            last_callback_ms.clone(),
        )?;
        stream
            .play()
            .map_err(|e| AudioError::Stream(e.to_string()))?;

        Ok(Self {
            stream: Some(stream),
            buffer,
            error,
            done,
            capturing,
            captured,
            started,
            last_callback_ms,
            device_name,
            device_rate,
            device_channels,
        })
    }

    /// Start a new capture: discard anything buffered so far and begin collecting samples.
    pub fn begin(&self) {
        self.capturing.store(false, Ordering::SeqCst);
        if let Ok(mut buf) = self.buffer.lock() {
            buf.clear();
        }
        self.captured.store(0, Ordering::SeqCst);
        self.capturing.store(true, Ordering::SeqCst);
    }

    /// Stop collecting samples, discard the buffer and keep the stream open for reuse.
    pub fn pause(&self) {
        self.capturing.store(false, Ordering::SeqCst);
        if let Ok(mut buf) = self.buffer.lock() {
            buf.clear();
        }
        self.captured.store(0, Ordering::SeqCst);
    }

    /// True if the audio callback delivered samples within the last second (the stream is
    /// still alive; Bluetooth headsets can go to sleep or disconnect).
    pub fn is_alive(&self) -> bool {
        let last = self.last_callback_ms.load(Ordering::Relaxed);
        let now = self.started.elapsed().as_millis() as u64;
        now.saturating_sub(last) < 1000
    }

    /// Seconds of audio captured so far (at the device rate).
    pub fn captured_seconds(&self) -> f32 {
        self.captured.load(Ordering::Relaxed) as f32 / self.device_rate as f32
    }

    /// RMS level of the last ~100 ms of captured audio (for the pill level meter).
    pub fn level(&self) -> f32 {
        let Ok(buf) = self.buffer.try_lock() else {
            return 0.0;
        };
        let window = (self.device_rate as usize / 10).max(1);
        let n = buf.len().min(window);
        if n == 0 {
            return 0.0;
        }
        rms(&buf[buf.len() - n..])
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Stop collecting, downmix/resample to 16 kHz mono and return the recording. The stream
    /// stays open so the recorder can be reused with [`Recorder::begin`].
    pub fn end(&self) -> Result<RecordedAudio, AudioError> {
        self.capturing.store(false, Ordering::SeqCst);
        if let Some(err) = self.error.lock().ok().and_then(|mut slot| slot.take()) {
            return Err(AudioError::Stream(err));
        }
        let mono = self
            .buffer
            .lock()
            .map(|mut b| std::mem::take(&mut *b))
            .unwrap_or_default();
        if mono.is_empty() {
            return Err(AudioError::Stream(
                "no audio samples were captured (check microphone permissions)".to_string(),
            ));
        }
        let samples = resample_to_16k(&mono, self.device_rate)?;
        let duration_s = samples.len() as f64 / TARGET_SAMPLE_RATE as f64;
        Ok(RecordedAudio {
            samples,
            device_name: self.device_name.clone(),
            device_rate: self.device_rate,
            device_channels: self.device_channels,
            duration_s,
        })
    }

    /// Stop capture, close the stream and return the recording.
    pub fn stop(mut self) -> Result<RecordedAudio, AudioError> {
        self.done.store(true, Ordering::SeqCst);
        // Dropping the stream stops the capture thread.
        self.stream.take();
        self.end()
    }
}

/// Record for a fixed number of seconds. Waits for the stream to actually start delivering
/// audio (Bluetooth/WASAPI startup can take ~1 s) and then captures `seconds` of audio.
pub fn record_fixed(
    device_name: Option<&str>,
    seconds: f32,
    max_seconds: f32,
) -> Result<RecordedAudio, AudioError> {
    let max_seconds = max_seconds.max(0.5);
    let seconds = seconds.clamp(0.5, max_seconds);
    let rec = Recorder::start(device_name, max_seconds)?;
    let target_samples = (seconds * rec.device_rate as f32).ceil() as usize;

    let started = Instant::now();
    let startup_timeout = Duration::from_secs(3);
    while rec.captured.load(Ordering::Relaxed) == 0 && started.elapsed() < startup_timeout {
        std::thread::sleep(Duration::from_millis(5));
    }
    let wall_guard = Duration::from_secs_f32(seconds + 5.0);
    while rec.captured.load(Ordering::Relaxed) < target_samples && started.elapsed() < wall_guard {
        std::thread::sleep(Duration::from_millis(10));
    }
    rec.stop()
}

#[allow(clippy::too_many_arguments)]
fn build_stream(
    device: &cpal::Device,
    config: StreamConfig,
    format: SampleFormat,
    buffer: Arc<Mutex<Vec<f32>>>,
    error: Arc<Mutex<Option<String>>>,
    max_samples: usize,
    done: Arc<AtomicBool>,
    capturing: Arc<AtomicBool>,
    captured: Arc<AtomicUsize>,
    started: Instant,
    last_callback_ms: Arc<AtomicU64>,
) -> Result<cpal::Stream, AudioError> {
    match format {
        SampleFormat::F32 => build_typed::<f32>(
            device,
            config,
            buffer,
            error,
            max_samples,
            done,
            capturing,
            captured,
            started,
            last_callback_ms,
        ),
        SampleFormat::I16 => build_typed::<i16>(
            device,
            config,
            buffer,
            error,
            max_samples,
            done,
            capturing,
            captured,
            started,
            last_callback_ms,
        ),
        SampleFormat::I32 => build_typed::<i32>(
            device,
            config,
            buffer,
            error,
            max_samples,
            done,
            capturing,
            captured,
            started,
            last_callback_ms,
        ),
        SampleFormat::U16 => build_typed::<u16>(
            device,
            config,
            buffer,
            error,
            max_samples,
            done,
            capturing,
            captured,
            started,
            last_callback_ms,
        ),
        SampleFormat::I8 => build_typed::<i8>(
            device,
            config,
            buffer,
            error,
            max_samples,
            done,
            capturing,
            captured,
            started,
            last_callback_ms,
        ),
        SampleFormat::U8 => build_typed::<u8>(
            device,
            config,
            buffer,
            error,
            max_samples,
            done,
            capturing,
            captured,
            started,
            last_callback_ms,
        ),
        SampleFormat::F64 => build_typed::<f64>(
            device,
            config,
            buffer,
            error,
            max_samples,
            done,
            capturing,
            captured,
            started,
            last_callback_ms,
        ),
        other => Err(AudioError::UnsupportedFormat(other.to_string())),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_typed<T>(
    device: &cpal::Device,
    config: StreamConfig,
    buffer: Arc<Mutex<Vec<f32>>>,
    error: Arc<Mutex<Option<String>>>,
    max_samples: usize,
    done: Arc<AtomicBool>,
    capturing: Arc<AtomicBool>,
    captured: Arc<AtomicUsize>,
    started: Instant,
    last_callback_ms: Arc<AtomicU64>,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let channels = (config.channels as usize).max(1);
    let err_cb = move |e: cpal::Error| {
        // Xruns (buffer under/overrun) are transient glitches; keep recording. Fatal errors
        // (device removed, stream invalidated, permission denied, …) are reported to the caller.
        if e.kind() == cpal::ErrorKind::Xrun {
            return;
        }
        if let Ok(mut slot) = error.try_lock()
            && slot.is_none()
        {
            *slot = Some(e.to_string());
        }
    };
    let stream = device
        .build_input_stream::<T, _, _>(
            config,
            move |data: &[T], _info| {
                last_callback_ms.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                if done.load(Ordering::Relaxed) || !capturing.load(Ordering::Relaxed) {
                    return;
                }
                // `try_lock` keeps the real-time callback non-blocking; if the lock is ever
                // contended we drop that block rather than stall the audio thread.
                let Ok(mut buf) = buffer.try_lock() else {
                    return;
                };
                let mut pushed = 0usize;
                for frame in data.chunks(channels) {
                    if buf.len() >= max_samples {
                        break;
                    }
                    let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                    buf.push(sum / frame.len().max(1) as f32);
                    pushed += 1;
                }
                if pushed > 0 {
                    captured.fetch_add(pushed, Ordering::Relaxed);
                }
            },
            err_cb,
            None,
        )
        .map_err(|e| AudioError::Stream(e.to_string()))?;
    Ok(stream)
}

/// Resample mono `f32` audio to 16 kHz using rubato's FFT resampler (`process_all` trims the
/// resampler's startup delay). Returns the input unchanged if it is already 16 kHz.
pub fn resample_to_16k(samples: &[f32], input_rate: u32) -> Result<Vec<f32>, AudioError> {
    if input_rate == TARGET_SAMPLE_RATE || samples.is_empty() {
        return Ok(samples.to_vec());
    }
    use audioadapter_buffers::direct::InterleavedSlice;
    use rubato::{Fft, FixedSync, Resampler};

    let mut resampler = Fft::<f32>::new(
        input_rate as usize,
        TARGET_SAMPLE_RATE as usize,
        1024,
        1,
        FixedSync::Both,
    )
    .map_err(|e| AudioError::Resample(e.to_string()))?;
    let input = InterleavedSlice::new(samples, 1, samples.len())
        .map_err(|e| AudioError::Resample(e.to_string()))?;
    let output = resampler
        .process_all(&input, samples.len(), None)
        .map_err(|e| AudioError::Resample(e.to_string()))?;
    Ok(output.take_data())
}

/// Read a 16 kHz mono WAV file (16/24/32-bit PCM or 32-bit float) into `f32` samples.
pub fn read_wav_16k_mono(path: &Path) -> Result<Vec<f32>, AudioError> {
    let mut reader = hound::WavReader::open(path).map_err(|e| AudioError::Wav(e.to_string()))?;
    let spec = reader.spec();
    if spec.sample_rate != TARGET_SAMPLE_RATE || spec.channels != 1 {
        return Err(AudioError::Wav(format!(
            "`{}` is {} Hz / {} channel(s); expected 16 kHz mono WAV",
            path.display(),
            spec.sample_rate,
            spec.channels
        )));
    }
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .map(|s| s.map(|v| v.clamp(-1.0, 1.0)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AudioError::Wav(e.to_string()))?,
        hound::SampleFormat::Int => {
            let bits = spec.bits_per_sample;
            match bits {
                1..=16 => {
                    let scale = 1.0f32 / 32768.0;
                    reader
                        .samples::<i16>()
                        .map(|s| s.map(|v| v as f32 * scale))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| AudioError::Wav(e.to_string()))?
                }
                17..=32 => {
                    let scale = 1.0f32 / (1u64 << (bits - 1)) as f32;
                    reader
                        .samples::<i32>()
                        .map(|s| s.map(|v| v as f32 * scale))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| AudioError::Wav(e.to_string()))?
                }
                other => {
                    return Err(AudioError::Wav(format!(
                        "unsupported integer bit depth: {other}"
                    )));
                }
            }
        }
    };
    if samples.is_empty() {
        return Err(AudioError::Wav("WAV contains no samples".to_string()));
    }
    Ok(samples)
}

/// Write 16 kHz mono `f32` samples as a 16-bit PCM WAV file.
pub fn write_wav_16k_mono(path: &Path, samples: &[f32]) -> Result<(), AudioError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: TARGET_SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer =
        hound::WavWriter::create(path, spec).map_err(|e| AudioError::Wav(e.to_string()))?;
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        writer
            .write_sample(v)
            .map_err(|e| AudioError::Wav(e.to_string()))?;
    }
    writer
        .finalize()
        .map_err(|e| AudioError::Wav(e.to_string()))?;
    Ok(())
}

/// Root-mean-square level of a sample buffer.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_of_silence_and_sine() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0.0; 100]), 0.0);
        let sine: Vec<f32> = (0..16_000)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16_000.0).sin())
            .collect();
        let level = rms(&sine);
        assert!((level - 0.707).abs() < 0.02, "rms was {level}");
    }

    #[test]
    fn resample_48k_to_16k_preserves_duration() {
        let input: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin())
            .collect();
        let out = resample_to_16k(&input, 48_000).unwrap();
        assert!(
            (out.len() as i64 - 16_000).abs() <= 4,
            "expected ~16000 samples, got {}",
            out.len()
        );
        assert!(rms(&out) > 0.5);
    }

    #[test]
    fn resample_16k_is_identity() {
        let input = vec![0.25f32; 1600];
        assert_eq!(resample_to_16k(&input, 16_000).unwrap(), input);
    }

    #[test]
    fn device_match_prefers_id_then_exact_name_then_substring() {
        let devices = vec![
            (
                "wasapi:{a}".to_string(),
                "Microphone (USB Audio)".to_string(),
            ),
            ("wasapi:{b}".to_string(), "Microphone (USB)".to_string()),
            ("wasapi:{c}".to_string(), "Microphone (USB)".to_string()),
        ];
        // Stable id picks the exact endpoint even when display names collide or overlap.
        assert_eq!(best_device_match(&devices, "wasapi:{b}"), Some(1));
        assert_eq!(best_device_match(&devices, "wasapi:{c}"), Some(2));
        // Legacy name settings still match exactly (first device with that name).
        assert_eq!(best_device_match(&devices, "Microphone (USB)"), Some(1));
        assert_eq!(
            best_device_match(&devices, "microphone (usb audio)"),
            Some(0)
        );
        // Substring selectors (CLI `--device`) prefer an exact match, then first substring.
        assert_eq!(best_device_match(&devices, "USB Audio"), Some(0));
        assert_eq!(best_device_match(&devices, "USB"), Some(0));
        assert_eq!(best_device_match(&devices, "  "), None);
        assert_eq!(best_device_match(&devices, "wasapi:{missing}"), None);
    }

    #[test]
    fn wav_roundtrip() {
        let dir = std::env::temp_dir().join("hinglish-core-audio-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("roundtrip.wav");
        let samples: Vec<f32> = (0..1600)
            .map(|i| (i as f32 / 1600.0 * 2.0 - 1.0) * 0.5)
            .collect();
        write_wav_16k_mono(&path, &samples).unwrap();
        let mut reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().sample_rate, 16_000);
        assert_eq!(reader.spec().channels, 1);
        assert_eq!(reader.spec().bits_per_sample, 16);
        let read: Vec<i16> = reader.samples::<i16>().map(|s| s.unwrap()).collect();
        assert_eq!(read.len(), samples.len());
        let _ = std::fs::remove_file(&path);
    }
}
