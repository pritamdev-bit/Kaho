//! WAV loading for Phase 0a. Recordings must be 16 kHz mono; convert other files with ffmpeg.

use std::path::Path;

use anyhow::{bail, Context, Result};
use hound::{SampleFormat, WavReader};

pub fn load_wav_16k_mono(path: &Path) -> Result<Vec<f32>> {
    let mut reader = WavReader::open(path)
        .with_context(|| format!("failed to open WAV `{}`", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate != 16_000 || spec.channels != 1 {
        bail!(
            "`{}` is {} Hz / {} channel(s); Phase 0a expects 16 kHz mono WAV.\nConvert it with:\n  ffmpeg -i \"{}\" -ar 16000 -ac 1 -c:a pcm_s16le \"{}\"",
            path.display(),
            spec.sample_rate,
            spec.channels,
            path.display(),
            path.display()
        );
    }

    let samples: Vec<f32> = match spec.sample_format {
        SampleFormat::Float => reader
            .samples::<f32>()
            .map(|s| s.map(|v| v.clamp(-1.0, 1.0)))
            .collect::<Result<Vec<_>, _>>()
            .with_context(|| format!("failed to read samples from `{}`", path.display()))?,
        SampleFormat::Int => {
            let bits = spec.bits_per_sample;
            match bits {
                1..=16 => {
                    let scale = 1.0f32 / 32768.0;
                    reader
                        .samples::<i16>()
                        .map(|s| s.map(|v| v as f32 * scale))
                        .collect::<Result<Vec<_>, _>>()
                        .with_context(|| {
                            format!("failed to read samples from `{}`", path.display())
                        })?
                }
                17..=32 => {
                    let scale = 1.0f32 / (1u64 << (bits - 1)) as f32;
                    reader
                        .samples::<i32>()
                        .map(|s| s.map(|v| v as f32 * scale))
                        .collect::<Result<Vec<_>, _>>()
                        .with_context(|| {
                            format!("failed to read samples from `{}`", path.display())
                        })?
                }
                other => bail!(
                    "`{}` uses {other}-bit integer samples, which is not supported; convert to 16-bit PCM",
                    path.display()
                ),
            }
        }
    };

    if samples.is_empty() {
        bail!("`{}` contains no audio samples", path.display());
    }
    Ok(samples)
}
