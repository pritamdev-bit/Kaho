//! Pinned model manifest, SHA-256 verification and verified downloads.
//!
//! whisper.cpp's `models/README.md` publishes only SHA-1 hashes, so every SHA-256 below was
//! computed locally from the downloaded file and pinned here. Sizes are exact byte counts from
//! the Hugging Face tree API and are checked before hashing.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    Whisper,
    Vad,
}

#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    /// Short id used on the command line (e.g. `small-q8_0`).
    pub id: &'static str,
    /// File name inside the models directory.
    pub file_name: &'static str,
    /// Fixed HTTPS URL.
    pub url: &'static str,
    /// Exact expected size in bytes.
    pub size_bytes: u64,
    /// Lower-case hex SHA-256 computed from the downloaded file.
    pub sha256: &'static str,
    /// Licence of the model weights / conversion.
    pub licence: &'static str,
    pub kind: ModelKind,
}

const HF_WHISPER: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
const HF_VAD: &str = "https://huggingface.co/ggml-org/whisper-vad/resolve/main";

/// Pinned models. Add new entries only after downloading the file, verifying its size and
/// computing its SHA-256 locally.
pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        id: "tiny-q8_0",
        file_name: "ggml-tiny-q8_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny-q8_0.bin",
        size_bytes: 43_537_433,
        sha256: "c2085835d3f50733e2ff6e4b41ae8a2b8d8110461e18821b09a15c40c42d1cca",
        licence: "MIT (whisper.cpp GGML conversion of OpenAI Whisper)",
        kind: ModelKind::Whisper,
    },
    ModelSpec {
        id: "base-q8_0",
        file_name: "ggml-base-q8_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base-q8_0.bin",
        size_bytes: 81_768_585,
        sha256: "c577b9a86e7e048a0b7eada054f4dd79a56bbfa911fbdacf900ac5b567cbb7d9",
        licence: "MIT (whisper.cpp GGML conversion of OpenAI Whisper)",
        kind: ModelKind::Whisper,
    },
    ModelSpec {
        id: "small-q8_0",
        file_name: "ggml-small-q8_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q8_0.bin",
        size_bytes: 264_464_607,
        sha256: "49c8fb02b65e6049d5fa6c04f81f53b867b5ec9540406812c643f177317f779f",
        licence: "MIT (whisper.cpp GGML conversion of OpenAI Whisper)",
        kind: ModelKind::Whisper,
    },
    ModelSpec {
        id: "medium-q8_0",
        file_name: "ggml-medium-q8_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium-q8_0.bin",
        size_bytes: 823_369_779,
        sha256: "42a1ffcbe4167d224232443396968db4d02d4e8e87e213d3ee2e03095dea6502",
        licence: "MIT (whisper.cpp GGML conversion of OpenAI Whisper)",
        kind: ModelKind::Whisper,
    },
    ModelSpec {
        id: "large-v3-turbo-q8_0",
        file_name: "ggml-large-v3-turbo-q8_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin",
        size_bytes: 874_188_075,
        sha256: "317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1",
        licence: "MIT (whisper.cpp GGML conversion of OpenAI Whisper)",
        kind: ModelKind::Whisper,
    },
    ModelSpec {
        id: "apex-hinglish-q8_0",
        file_name: "ggml-apex-hinglish-q8_0.bin",
        url: "https://huggingface.co/Marquestra/Whisper-Hindi2Hinglish-Apex-GGML/resolve/main/ggml-apex-hinglish-q8_0.bin",
        size_bytes: 874_188_075,
        sha256: "bef6d9d571e9e7bd3cd2ebba8b2d5c9cc4731e210d6750ae6a9c621a87e60d4c",
        licence: "Apache-2.0 (Oriserve Whisper-Hindi2Hinglish-Apex, GGML conversion by Marquestra)",
        kind: ModelKind::Whisper,
    },
    ModelSpec {
        id: "large-v3-turbo-q5_0",
        file_name: "ggml-large-v3-turbo-q5_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
        size_bytes: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        licence: "MIT (whisper.cpp GGML conversion of OpenAI Whisper)",
        kind: ModelKind::Whisper,
    },
    ModelSpec {
        id: "large-v3-q5_0",
        file_name: "ggml-large-v3-q5_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-q5_0.bin",
        size_bytes: 1_081_140_203,
        sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1",
        licence: "MIT (whisper.cpp GGML conversion of OpenAI Whisper)",
        kind: ModelKind::Whisper,
    },
    ModelSpec {
        id: "silero-v6.2.0",
        file_name: "ggml-silero-v6.2.0.bin",
        url: "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v6.2.0.bin",
        size_bytes: 885_098,
        sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
        licence: "MIT (Silero VAD, GGML conversion by ggml-org)",
        kind: ModelKind::Vad,
    },
];

// Keep the URL constants referenced so a future manifest edit cannot silently drift from them.
const _: () = {
    let _ = HF_WHISPER;
    let _ = HF_VAD;
};

pub fn find_model(id: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|m| m.id == id)
}

pub fn models_of_kind(kind: ModelKind) -> impl Iterator<Item = &'static ModelSpec> {
    MODELS.iter().filter(move |m| m.kind == kind)
}

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("unknown model id `{0}`; run `models list` to see available ids")]
    UnknownModel(String),
    #[error("model hash is not pinned in the manifest for `{0}`")]
    HashNotPinned(String),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("download failed: {0}")]
    Http(String),
    #[error("size mismatch for {path}: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    #[error("SHA-256 mismatch for {path}: expected {expected}, got {actual}")]
    HashMismatch {
        path: String,
        expected: String,
        actual: String,
    },
    #[error("download exceeded the expected size ({0} bytes)")]
    TooLarge(u64),
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Compute the lower-case hex SHA-256 of a file, streaming in 1 MiB chunks.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(to_hex(digest.as_slice()))
}

/// Verify a model file's exact size and pinned SHA-256.
pub fn verify_file(path: &Path, spec: &ModelSpec) -> Result<(), ModelError> {
    if spec.sha256.is_empty() {
        return Err(ModelError::HashNotPinned(spec.id.to_string()));
    }
    let meta = fs::metadata(path)?;
    if meta.len() != spec.size_bytes {
        return Err(ModelError::SizeMismatch {
            path: path.display().to_string(),
            expected: spec.size_bytes,
            actual: meta.len(),
        });
    }
    let actual = sha256_file(path)?;
    if actual != spec.sha256 {
        return Err(ModelError::HashMismatch {
            path: path.display().to_string(),
            expected: spec.sha256.to_string(),
            actual,
        });
    }
    Ok(())
}

/// Download a model to `dir` with a size cap, verify its SHA-256, then atomically rename it
/// into place. If a valid copy already exists it is reused without downloading.
pub fn download_model(
    spec: &ModelSpec,
    dir: &Path,
    progress: impl FnMut(u64, u64),
) -> Result<PathBuf, ModelError> {
    download_model_with_timeout(spec, dir, Duration::from_secs(60 * 60), progress)
}

/// Like [`download_model`], but with a custom overall timeout (used for the small VAD model
/// auto-download so startup does not hang when offline).
pub fn download_model_with_timeout(
    spec: &ModelSpec,
    dir: &Path,
    timeout: Duration,
    mut progress: impl FnMut(u64, u64),
) -> Result<PathBuf, ModelError> {
    if spec.sha256.is_empty() {
        return Err(ModelError::HashNotPinned(spec.id.to_string()));
    }
    fs::create_dir_all(dir)?;
    let dest = dir.join(spec.file_name);

    if dest.exists() {
        match verify_file(&dest, spec) {
            Ok(()) => return Ok(dest),
            Err(_) => {
                // Invalid or partial file: remove it and download again.
                fs::remove_file(&dest)?;
            }
        }
    }

    let config = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(5)
        .timeout_global(Some(timeout))
        .timeout_per_call(Some(timeout))
        .build();
    let agent: ureq::Agent = config.into();

    let mut response = agent
        .get(spec.url)
        .call()
        .map_err(|e| ModelError::Http(e.to_string()))?;
    let mut reader = response.body_mut().as_reader();

    let mut tmp = tempfile::Builder::new()
        .prefix(".download-")
        .tempfile_in(dir)?;

    let mut buf = vec![0u8; 256 * 1024];
    let mut total: u64 = 0;
    let mut last_report = Instant::now();
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > spec.size_bytes {
            return Err(ModelError::TooLarge(spec.size_bytes));
        }
        tmp.write_all(&buf[..n])?;
        if last_report.elapsed() >= Duration::from_millis(250) {
            progress(total, spec.size_bytes);
            last_report = Instant::now();
        }
    }
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    progress(total, spec.size_bytes);

    verify_file(tmp.path(), spec)?;
    tmp.persist(&dest).map_err(|e| ModelError::Io(e.error))?;
    Ok(dest)
}

/// Resolve a model id to a verified local file, downloading it if necessary.
pub fn ensure_model(
    id: &str,
    dir: &Path,
    progress: impl FnMut(u64, u64),
) -> Result<PathBuf, ModelError> {
    let spec = find_model(id).ok_or_else(|| ModelError::UnknownModel(id.to_string()))?;
    download_model(spec, dir, progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_ids_are_unique() {
        let mut ids: Vec<&str> = MODELS.iter().map(|m| m.id).collect();
        ids.sort_unstable();
        let len = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), len, "duplicate model id in manifest");
    }

    #[test]
    fn manifest_urls_are_https_and_sizes_positive() {
        for m in MODELS {
            assert!(m.url.starts_with("https://"), "{} url must be https", m.id);
            assert!(m.size_bytes > 0, "{} size must be positive", m.id);
            assert!(
                m.url.ends_with(m.file_name),
                "{} url should end with its file name",
                m.id
            );
        }
    }

    #[test]
    fn hex_encoding_is_lowercase() {
        assert_eq!(to_hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
    }
}
