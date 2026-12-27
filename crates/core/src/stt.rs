//! whisper-rs engine wrapper.
//!
//! Design constraints (see `research/plan-review.md` §3.2):
//! - One `WhisperContext` + one reused `WhisperState` per engine.
//! - One `FullParams` template built at startup and cloned per dictation, because whisper-rs
//!   0.16.0's `FullParams` has no `Drop` and leaks strings/closures set through its setters.
//! - Never call `set_abort_callback_safe` (type-confused trampoline, undefined behaviour).
//! - Callbacks are not installed here; if one is ever needed, use a raw callback with a
//!   `catch_unwind`-protected trampoline.

use std::path::PathBuf;
use std::time::Instant;

use serde::Serialize;
use thiserror::Error;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperError,
    WhisperState, WhisperVadContext, WhisperVadContextParams, WhisperVadParams,
};

/// whisper.cpp version linked into this build.
pub fn whisper_cpp_version() -> &'static str {
    whisper_rs::WHISPER_CPP_VERSION
}

#[derive(Debug, Error)]
pub enum SttError {
    #[error("failed to load Whisper model `{path}`: {source}")]
    Load {
        path: String,
        #[source]
        source: WhisperError,
    },
    #[error("Whisper error: {0}")]
    Whisper(#[from] WhisperError),
    #[error("audio is empty")]
    EmptyAudio,
}

/// Silero VAD configuration passed to whisper.cpp's built-in VAD.
#[derive(Debug, Clone)]
pub struct VadConfig {
    pub model_path: PathBuf,
    pub threshold: f32,
    pub min_speech_duration_ms: i32,
    pub min_silence_duration_ms: i32,
    pub speech_pad_ms: i32,
    pub samples_overlap: f32,
}

impl VadConfig {
    /// Defaults match whisper.cpp / whisper-rs: threshold 0.5, min speech 250 ms,
    /// min silence 100 ms, speech pad 30 ms, overlap 0.1 s.
    pub fn new(model_path: impl Into<PathBuf>) -> Self {
        Self {
            model_path: model_path.into(),
            threshold: 0.5,
            min_speech_duration_ms: 250,
            min_silence_duration_ms: 100,
            speech_pad_ms: 30,
            samples_overlap: 0.1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SttConfig {
    pub model_path: PathBuf,
    /// `"hi"`, `"en"` or `"auto"`. Pinned by default; auto-detect is for benchmarking only.
    pub language: String,
    pub initial_prompt: Option<String>,
    /// `Some(n)` selects beam search; `None` selects greedy decoding.
    pub beam_size: Option<u32>,
    /// Greedy `best_of` (whisper.cpp default is 5; 1 is the fast deterministic path).
    pub best_of: u32,
    pub temperature: f32,
    /// 0.0 disables temperature fallback (only the initial temperature is used).
    pub temperature_inc: f32,
    pub no_context: bool,
    pub suppress_nst: bool,
    /// 0 = whisper.cpp default (full 30 s audio context).
    pub audio_ctx: i32,
    pub flash_attn: bool,
    /// Use the GPU backend when one was compiled in. Set to false to force CPU.
    pub use_gpu: bool,
    pub n_threads: Option<i32>,
    pub single_segment: bool,
    pub no_timestamps: bool,
    pub vad: Option<VadConfig>,
}

impl SttConfig {
    pub fn new(model_path: impl Into<PathBuf>) -> Self {
        Self {
            model_path: model_path.into(),
            language: "hi".to_string(),
            initial_prompt: None,
            beam_size: None,
            best_of: 1,
            temperature: 0.0,
            temperature_inc: 0.2,
            no_context: true,
            suppress_nst: true,
            audio_ctx: 0,
            flash_attn: false,
            use_gpu: true,
            n_threads: None,
            single_segment: false,
            no_timestamps: true,
            vad: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SegmentInfo {
    pub index: i32,
    /// Start timestamp in centiseconds (10 ms units), as reported by whisper.cpp.
    pub start_cs: i64,
    pub end_cs: i64,
    pub text: String,
    pub no_speech_prob: f32,
    pub avg_token_prob: f32,
    pub n_tokens: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Transcript {
    pub text: String,
    pub segments: Vec<SegmentInfo>,
    pub elapsed_ms: f64,
    pub audio_duration_s: f64,
    pub rtf: f64,
    pub language: String,
    pub whisper_cpp_version: &'static str,
    /// Number of speech segments found by the standalone Silero VAD gate, if VAD is enabled.
    /// `Some(0)` means the recording was rejected as non-speech and `full()` was never called.
    pub vad_segments: Option<usize>,
}

impl Transcript {
    pub fn max_no_speech_prob(&self) -> f32 {
        self.segments
            .iter()
            .map(|s| s.no_speech_prob)
            .fold(0.0f32, f32::max)
    }

    pub fn min_avg_token_prob(&self) -> f32 {
        self.segments
            .iter()
            .map(|s| s.avg_token_prob)
            .fold(1.0f32, f32::min)
    }
}

struct VadRuntime {
    ctx: WhisperVadContext,
    params: WhisperVadParams,
}

pub struct SttEngine {
    // Field order matters: `state` is dropped before `_ctx`.
    state: WhisperState,
    _ctx: WhisperContext,
    template: FullParams<'static, 'static>,
    /// Standalone Silero VAD gate. whisper.cpp's built-in VAD only filters speech segments for
    /// decoding; when it finds no speech it still decodes the original audio and can hallucinate.
    /// Running the VAD separately lets us reject non-speech before calling `full()`.
    vad: Option<VadRuntime>,
    config: SttConfig,
}

impl SttEngine {
    pub fn new(config: SttConfig) -> Result<Self, SttError> {
        // Redirect whisper.cpp/ggml logs away from stdout/stderr. Without a log/tracing backend
        // feature this effectively silences them, which also keeps transcript text out of logs.
        whisper_rs::install_logging_hooks();
        let mut ctx_params = WhisperContextParameters::default();
        ctx_params.flash_attn(config.flash_attn);
        ctx_params.use_gpu(config.use_gpu);
        let ctx =
            WhisperContext::new_with_params(&config.model_path, ctx_params).map_err(|source| {
                SttError::Load {
                    path: config.model_path.display().to_string(),
                    source,
                }
            })?;
        let state = ctx.create_state()?;
        let template = build_template(&config);
        let vad = match &config.vad {
            Some(vad_cfg) => {
                let path = vad_cfg.model_path.to_string_lossy().into_owned();
                let mut ctx_params = WhisperVadContextParams::default();
                ctx_params.set_n_threads(1);
                ctx_params.set_use_gpu(false);
                let ctx = WhisperVadContext::new(&path, ctx_params)?;
                Some(VadRuntime {
                    ctx,
                    params: build_vad_params(vad_cfg),
                })
            }
            None => None,
        };
        Ok(Self {
            state,
            _ctx: ctx,
            template,
            vad,
            config,
        })
    }

    pub fn config(&self) -> &SttConfig {
        &self.config
    }

    /// Warm up the model/state by running a short inference on silence with VAD disabled.
    /// This allocates compute buffers and compiles GPU pipelines so the first real dictation
    /// is fast. Output is discarded.
    pub fn warm_up(&mut self) -> Result<(), SttError> {
        let mut params: FullParams<'static, 'static> =
            FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let language: Option<&'static str> = if self.config.language.is_empty()
            || self.config.language.eq_ignore_ascii_case("auto")
        {
            None
        } else {
            Some(Box::leak(self.config.language.clone().into_boxed_str()))
        };
        params.set_language(language);
        params.set_no_context(true);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_no_timestamps(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_temperature(0.0);
        params.set_temperature_inc(0.0);
        if let Some(n) = self.config.n_threads {
            params.set_n_threads(n);
        }
        let silence = vec![0.0f32; 16_000];
        self.state.full(params, &silence)?;
        Ok(())
    }

    /// Transcribe 16 kHz mono `f32` samples.
    pub fn transcribe(&mut self, samples: &[f32]) -> Result<Transcript, SttError> {
        if samples.is_empty() {
            return Err(SttError::EmptyAudio);
        }
        let audio_duration_s = samples.len() as f64 / 16_000.0;
        let start = Instant::now();

        // Standalone VAD gate: reject non-speech before decoding. whisper.cpp's built-in VAD
        // still decodes the original audio when it finds no speech segments, which hallucinates.
        let mut vad_segments = None;
        if let Some(vad) = &mut self.vad {
            let segments = vad.ctx.segments_from_samples(vad.params, samples)?;
            let count = segments.num_segments().max(0) as usize;
            vad_segments = Some(count);
            if count == 0 {
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                return Ok(Transcript {
                    text: String::new(),
                    segments: Vec::new(),
                    elapsed_ms,
                    audio_duration_s,
                    rtf: if audio_duration_s > 0.0 {
                        (elapsed_ms / 1000.0) / audio_duration_s
                    } else {
                        0.0
                    },
                    language: self.config.language.clone(),
                    whisper_cpp_version: whisper_cpp_version(),
                    vad_segments,
                });
            }
        }

        let params = self.template.clone();
        self.state.full(params, samples)?;
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

        let mut text = String::new();
        let mut segments = Vec::new();
        for (i, seg) in self.state.as_iter().enumerate() {
            let seg_text = seg.to_str_lossy()?.into_owned();
            let n_tokens = seg.n_tokens();
            let mut sum = 0.0f32;
            let mut count = 0i32;
            for t in 0..n_tokens {
                if let Some(tok) = seg.get_token(t) {
                    let p = tok.token_probability();
                    if p.is_finite() {
                        sum += p;
                        count += 1;
                    }
                }
            }
            let avg_token_prob = if count > 0 { sum / count as f32 } else { 0.0 };
            text.push_str(&seg_text);
            segments.push(SegmentInfo {
                index: i as i32,
                start_cs: seg.start_timestamp(),
                end_cs: seg.end_timestamp(),
                text: seg_text,
                no_speech_prob: seg.no_speech_probability(),
                avg_token_prob,
                n_tokens,
            });
        }

        let rtf = if audio_duration_s > 0.0 {
            (elapsed_ms / 1000.0) / audio_duration_s
        } else {
            0.0
        };
        Ok(Transcript {
            text: text.trim().to_string(),
            segments,
            elapsed_ms,
            audio_duration_s,
            rtf,
            language: self.config.language.clone(),
            whisper_cpp_version: whisper_cpp_version(),
            vad_segments,
        })
    }
}

fn build_vad_params(vad: &VadConfig) -> WhisperVadParams {
    let mut vp = WhisperVadParams::new();
    vp.set_threshold(vad.threshold);
    vp.set_min_speech_duration(vad.min_speech_duration_ms);
    vp.set_min_silence_duration(vad.min_silence_duration_ms);
    vp.set_speech_pad(vad.speech_pad_ms);
    vp.set_samples_overlap(vad.samples_overlap);
    vp
}

fn build_template(config: &SttConfig) -> FullParams<'static, 'static> {
    let strategy = match config.beam_size {
        Some(beam_size) if beam_size > 0 => SamplingStrategy::BeamSearch {
            beam_size: beam_size as i32,
            patience: -1.0,
        },
        _ => SamplingStrategy::Greedy {
            best_of: config.best_of.max(1) as i32,
        },
    };
    let mut params: FullParams<'static, 'static> = FullParams::new(strategy);

    // `set_language` keeps the pointer, so the string must live for 'static. The template is
    // built once per engine, so leaking one small string here is intentional and bounded.
    let language: Option<&'static str> =
        if config.language.is_empty() || config.language.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(Box::leak(config.language.clone().into_boxed_str()))
        };
    params.set_language(language);

    if let Some(prompt) = &config.initial_prompt
        && !prompt.is_empty()
    {
        params.set_initial_prompt(prompt);
    }

    params.set_no_context(config.no_context);
    params.set_suppress_blank(true);
    params.set_suppress_nst(config.suppress_nst);
    params.set_no_timestamps(config.no_timestamps);
    params.set_single_segment(config.single_segment);
    params.set_temperature(config.temperature);
    params.set_temperature_inc(config.temperature_inc);
    params.set_audio_ctx(config.audio_ctx);

    // whisper.cpp defaults print_progress and print_timestamps to true; keep stdout clean and
    // avoid leaking transcript text into logs.
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_debug_mode(false);

    if let Some(n_threads) = config.n_threads {
        params.set_n_threads(n_threads);
    }

    if let Some(vad) = &config.vad {
        let vad_path: &'static str = Box::leak(
            vad.model_path
                .to_string_lossy()
                .into_owned()
                .into_boxed_str(),
        );
        params.set_vad_model_path(Some(vad_path));
        params.set_vad_params(build_vad_params(vad));
        params.enable_vad(true);
    }

    params
}
