mod mem;
mod metrics;
mod wav;

use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use hinglish_core::audio;
use hinglish_core::models::{self, ModelKind, ModelSpec};
use hinglish_core::sanitize;
use hinglish_core::script;
use hinglish_core::stt::{SttConfig, SttEngine, Transcript, VadConfig, whisper_cpp_version};
use hinglish_core::transliterate::Converter;
use serde::Serialize;

#[derive(Parser)]
#[command(
    name = "hinglish-bench",
    version,
    about = "Phase 0 accuracy lab for the Hinglish voice typing app"
)]
struct Cli {
    /// Directory where models are stored (default: ./models or $HINGLISH_MODELS_DIR)
    #[arg(long, global = true, env = "HINGLISH_MODELS_DIR")]
    models_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

impl Cli {
    fn models_dir(&self) -> PathBuf {
        self.models_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("models"))
    }
}

#[derive(Subcommand)]
enum Command {
    /// List, download and verify pinned models
    Models {
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
    /// Transcribe one WAV file (16 kHz mono) and print raw output, script mix, timing and memory
    Run(RunArgs),
    /// Run a matrix of configs over references.tsv and write a report
    Matrix(MatrixArgs),
    /// List available microphone input devices
    Devices,
    /// Record one 16 kHz mono WAV file from the microphone
    Record(RecordArgs),
    /// Record the phrase list into recordings/ and update references.tsv
    RecordSet(RecordSetArgs),
    /// Convert Devanagari text to casual Roman Hinglish (Phase 1 converter)
    Convert { text: Vec<String> },
    /// Apply the converter to hypotheses in a matrix results.tsv and compare WER/CER
    EvalConverter(EvalConverterArgs),
    /// Headless end-to-end pipeline: record (or WAV) -> VAD gate -> STT -> convert -> sanitise -> print
    Pipeline(PipelineArgs),
}

#[derive(Args)]
struct PipelineArgs {
    /// Model id from the manifest or a path to a .bin file
    #[arg(long, default_value = "large-v3-turbo-q8_0")]
    model: String,
    /// Use an existing 16 kHz mono WAV instead of recording from the microphone
    #[arg(long)]
    wav: Option<PathBuf>,
    /// Recording duration in seconds (ignored with --wav)
    #[arg(long, default_value_t = 6.0)]
    seconds: f32,
    /// Input device name substring (default: system default input device)
    #[arg(long)]
    device: Option<String>,
    /// Language: hi, en or auto
    #[arg(long, default_value = "hi")]
    language: String,
    /// Disable the Silero VAD gate
    #[arg(long)]
    no_vad: bool,
    /// Force CPU inference
    #[arg(long)]
    cpu: bool,
    /// Number of threads (default: whisper.cpp default)
    #[arg(long)]
    threads: Option<i32>,
    /// Enable flash attention
    #[arg(long)]
    flash_attn: bool,
    /// Print JSON instead of the human summary
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct EvalConverterArgs {
    /// results.tsv produced by `matrix`
    #[arg(long, default_value = "crates/bench/report/phase0a/results.tsv")]
    results: PathBuf,
    /// Output directory for converted results/summary
    #[arg(long, default_value = "crates/bench/report/phase0a-converted")]
    out: PathBuf,
    /// Only evaluate configs whose id contains this substring (e.g. "|hi|")
    #[arg(long)]
    filter: Option<String>,
}

#[derive(Args)]
struct RecordArgs {
    /// Output WAV path (16 kHz mono 16-bit PCM)
    #[arg(long)]
    out: PathBuf,
    /// Recording duration in seconds
    #[arg(long, default_value_t = 6.0)]
    seconds: f32,
    /// Input device name substring (default: system default input device)
    #[arg(long)]
    device: Option<String>,
}

#[derive(Args)]
struct RecordSetArgs {
    /// Phrase list TSV: id<TAB>text<TAB>category[<TAB>seconds]
    #[arg(long, default_value = "crates/bench/phrases.tsv")]
    phrases: PathBuf,
    /// Output directory for WAV files
    #[arg(long, default_value = "crates/bench/recordings")]
    out_dir: PathBuf,
    /// references.tsv to create/update (paths are written relative to this file)
    #[arg(long, default_value = "crates/bench/references.tsv")]
    references: PathBuf,
    /// Seconds per phrase
    #[arg(long, default_value_t = 6.0)]
    seconds: f32,
    /// Re-record phrases whose WAV already exists
    #[arg(long)]
    force: bool,
    /// Only record phrases in this category
    #[arg(long)]
    category: Option<String>,
    /// Input device name substring (default: system default input device)
    #[arg(long)]
    device: Option<String>,
}

#[derive(Subcommand)]
enum ModelsCmd {
    /// List pinned models and whether their SHA-256 is pinned
    List,
    /// Download and verify models (by id, or --all)
    Download {
        ids: Vec<String>,
        #[arg(long)]
        all: bool,
    },
    /// Verify already-downloaded models
    Verify { ids: Vec<String> },
}

#[derive(Args)]
struct RunArgs {
    /// Model id from the manifest (e.g. small-q8_0) or a path to a .bin file
    #[arg(long)]
    model: String,
    /// 16 kHz mono WAV file
    #[arg(long)]
    wav: PathBuf,
    /// Language: hi, en or auto
    #[arg(long, default_value = "hi")]
    language: String,
    /// Initial prompt text
    #[arg(long)]
    prompt: Option<String>,
    /// Beam size (omit for greedy decoding)
    #[arg(long)]
    beam: Option<u32>,
    /// Greedy best_of (default 1)
    #[arg(long, default_value_t = 1)]
    best_of: u32,
    /// Initial temperature (default 0.0)
    #[arg(long, default_value_t = 0.0)]
    temperature: f32,
    /// Temperature increment; 0.0 disables fallback (default 0.2)
    #[arg(long, default_value_t = 0.2)]
    temperature_inc: f32,
    /// Use previous text as context (default: no_context = true)
    #[arg(long)]
    context: bool,
    /// Disable suppress_nst (default: suppress_nst = true)
    #[arg(long)]
    no_suppress_nst: bool,
    /// Audio context size (0 = whisper.cpp default)
    #[arg(long, default_value_t = 0)]
    audio_ctx: i32,
    /// Enable flash attention
    #[arg(long)]
    flash_attn: bool,
    /// Force CPU inference even when a GPU backend is compiled in
    #[arg(long)]
    cpu: bool,
    /// Number of threads (default: whisper.cpp default)
    #[arg(long)]
    threads: Option<i32>,
    /// Force single-segment output
    #[arg(long)]
    single_segment: bool,
    /// Enable Silero VAD (uses the pinned silero-v6.2.0 model unless --vad-model is given)
    #[arg(long)]
    vad: bool,
    /// Path to a VAD model (implies --vad)
    #[arg(long)]
    vad_model: Option<PathBuf>,
    /// Print JSON instead of the human summary
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct MatrixArgs {
    /// TSV file: file<TAB>reference[<TAB>category]; paths are relative to the TSV
    #[arg(long, default_value = "crates/bench/references.tsv")]
    references: PathBuf,
    /// Comma-separated model ids (or paths)
    #[arg(long, value_delimiter = ',', required = true)]
    models: Vec<String>,
    /// Comma-separated languages: hi, en, auto
    #[arg(long, value_delimiter = ',', default_value = "hi")]
    languages: Vec<String>,
    /// Comma-separated prompt presets: none, roman, devanagari
    #[arg(long, value_delimiter = ',', default_value = "none")]
    prompts: Vec<String>,
    /// Comma-separated beam settings: greedy or an integer beam size
    #[arg(long, value_delimiter = ',', default_value = "greedy")]
    beams: Vec<String>,
    /// Comma-separated suppress_nst settings: on, off
    #[arg(long, value_delimiter = ',', default_value = "on")]
    suppress_nst: Vec<String>,
    /// Comma-separated VAD settings: on, off
    #[arg(long, value_delimiter = ',', default_value = "off")]
    vad: Vec<String>,
    /// Temperature increment (0.0 disables fallback)
    #[arg(long, default_value_t = 0.2)]
    temperature_inc: f32,
    /// Audio context size (0 = whisper.cpp default)
    #[arg(long, default_value_t = 0)]
    audio_ctx: i32,
    /// Enable flash attention
    #[arg(long)]
    flash_attn: bool,
    /// Force CPU inference even when a GPU backend is compiled in
    #[arg(long)]
    cpu: bool,
    /// Number of threads (default: whisper.cpp default)
    #[arg(long)]
    threads: Option<i32>,
    /// Output directory for results.tsv, summary.tsv and report.md
    #[arg(long, default_value = "crates/bench/report/latest")]
    out: PathBuf,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let models_dir = cli.models_dir();
    match cli.command {
        Command::Models { cmd } => cmd_models(cmd, &models_dir),
        Command::Run(args) => cmd_run(args, &models_dir),
        Command::Matrix(args) => cmd_matrix(args, &models_dir),
        Command::Devices => cmd_devices(),
        Command::Record(args) => cmd_record(args),
        Command::RecordSet(args) => cmd_record_set(args),
        Command::Convert { text } => {
            let input = text.join(" ");
            println!("{}", Converter::new().convert(&input));
            Ok(())
        }
        Command::EvalConverter(args) => cmd_eval_converter(args),
        Command::Pipeline(args) => cmd_pipeline(args, &models_dir),
    }
}

fn cmd_pipeline(args: PipelineArgs, models_dir: &Path) -> Result<()> {
    let model_path = resolve_model(&args.model, models_dir)?;
    let vad_path = if args.no_vad {
        None
    } else {
        Some(resolve_vad(&None, models_dir)?)
    };

    let (samples, source) = match &args.wav {
        Some(path) => (
            wav::load_wav_16k_mono(path)?,
            format!("wav {}", path.display()),
        ),
        None => {
            eprintln!(
                "Recording {:.1} s from {} ...",
                args.seconds,
                args.device.as_deref().unwrap_or("the default input device")
            );
            let rec = audio::record_fixed(args.device.as_deref(), args.seconds, 30.0)?;
            (
                rec.samples,
                format!(
                    "mic `{}` ({} Hz, {} ch)",
                    rec.device_name, rec.device_rate, rec.device_channels
                ),
            )
        }
    };

    let mut config = SttConfig::new(&model_path);
    config.language = args.language.clone();
    config.use_gpu = !args.cpu;
    config.n_threads = args.threads;
    config.flash_attn = args.flash_attn;
    if let Some(vad) = vad_path {
        config.vad = Some(VadConfig::new(vad));
    }

    let mut engine = SttEngine::new(config)?;
    let transcript = engine.transcribe(&samples)?;
    let audio_rms = audio::rms(&samples);
    let likely_hallucination = transcript.is_likely_hallucination(audio_rms);
    let converter = Converter::new();
    let roman = converter.convert(&transcript.text);
    let final_text = sanitize::sanitize(&roman);

    if args.json {
        let out = serde_json::json!({
            "model": args.model,
            "source": source,
            "audio_duration_s": transcript.audio_duration_s,
            "audio_rms": audio_rms,
            "vad_segments": transcript.vad_segments,
            "vad_speech_s": transcript.vad_speech_s,
            "elapsed_ms": transcript.elapsed_ms,
            "rtf": transcript.rtf,
            "segments": transcript.segments,
            "raw": transcript.text,
            "roman": roman,
            "final": final_text,
            "likely_hallucination": likely_hallucination,
            "injectable": !final_text.is_empty() && !likely_hallucination,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!("model:        {} ({})", args.model, model_path.display());
        println!("source:       {source}");
        println!("audio:        {:.2} s", transcript.audio_duration_s);
        if let Some(n) = transcript.vad_segments {
            println!("vad segments: {n}");
        }
        println!(
            "elapsed:      {:.0} ms (RTF {:.2})",
            transcript.elapsed_ms, transcript.rtf
        );
        if transcript.text.is_empty() {
            println!("result:       no speech detected — nothing would be injected");
        } else {
            println!("raw ({}): {}", args.language, transcript.text);
            println!("roman:        {roman}");
            println!("final:        {final_text}");
        }
    }
    Ok(())
}

fn cmd_eval_converter(args: EvalConverterArgs) -> Result<()> {
    let converter = Converter::new();
    let text = fs::read_to_string(&args.results)
        .with_context(|| format!("failed to read `{}`", args.results.display()))?;
    let mut lines = text.lines();
    let header: Vec<&str> = lines
        .next()
        .context("results.tsv is empty")?
        .split('\t')
        .collect();
    let col = |name: &str| -> Result<usize> {
        header
            .iter()
            .position(|h| *h == name)
            .ok_or_else(|| anyhow::anyhow!("results.tsv is missing column `{name}`"))
    };
    let c_config = col("config_id")?;
    let c_file = col("file")?;
    let c_category = col("category")?;
    let c_reference = col("reference")?;
    let c_hypothesis = col("hypothesis")?;
    let c_wer = col("wer")?;
    let c_cer = col("cer")?;

    struct ConvRow {
        config_id: String,
        file: String,
        category: String,
        reference: String,
        original: String,
        converted: String,
        orig_wer: f64,
        orig_cer: f64,
        wer: f64,
        cer: f64,
    }

    let mut rows: Vec<ConvRow> = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() <= c_wer.max(c_cer) {
            continue;
        }
        let config_id = cols[c_config].to_string();
        if let Some(filter) = &args.filter
            && !config_id.contains(filter.as_str())
        {
            continue;
        }
        let reference = cols[c_reference].to_string();
        let original = cols[c_hypothesis].to_string();
        let converted = converter.convert(&original);
        let w = metrics::wer(&reference, &converted);
        let c = metrics::cer(&reference, &converted);
        rows.push(ConvRow {
            config_id,
            file: cols[c_file].to_string(),
            category: cols[c_category].to_string(),
            reference,
            original,
            converted,
            orig_wer: cols[c_wer].parse().unwrap_or(0.0),
            orig_cer: cols[c_cer].parse().unwrap_or(0.0),
            wer: w.wer,
            cer: c,
        });
    }
    if rows.is_empty() {
        bail!("no rows matched in `{}`", args.results.display());
    }

    fs::create_dir_all(&args.out)?;
    // Per-row output.
    let mut f = fs::File::create(args.out.join("results-converted.tsv"))?;
    writeln!(
        f,
        "config_id\tfile\tcategory\treference\toriginal_hypothesis\tconverted_hypothesis\torig_wer\torig_cer\twer\tcer"
    )?;
    for r in &rows {
        writeln!(
            f,
            "{}\t{}\t{}\t{}\t{}\t{}\t{:.4}\t{:.4}\t{:.4}\t{:.4}",
            clean(&r.config_id),
            clean(&r.file),
            clean(&r.category),
            clean(&r.reference),
            clean(&r.original),
            clean(&r.converted),
            r.orig_wer,
            r.orig_cer,
            r.wer,
            r.cer
        )?;
    }

    // Aggregate per config.
    let mut order: Vec<String> = Vec::new();
    let mut by_config: HashMap<String, Vec<&ConvRow>> = HashMap::new();
    for r in &rows {
        if !by_config.contains_key(&r.config_id) {
            order.push(r.config_id.clone());
        }
        by_config.entry(r.config_id.clone()).or_default().push(r);
    }
    let mut sf = fs::File::create(args.out.join("summary-converted.tsv"))?;
    writeln!(
        sf,
        "config_id\tn\torig_wer\torig_cer\tconverted_wer\tconverted_cer"
    )?;
    println!(
        "\n{:<62} {:>9} {:>9} {:>9} {:>9}",
        "config", "orig WER", "conv WER", "orig CER", "conv CER"
    );
    for cfg in &order {
        let rs = &by_config[cfg];
        let n = rs.len() as f64;
        let ow = rs.iter().map(|r| r.orig_wer).sum::<f64>() / n;
        let oc = rs.iter().map(|r| r.orig_cer).sum::<f64>() / n;
        let cw = rs.iter().map(|r| r.wer).sum::<f64>() / n;
        let cc = rs.iter().map(|r| r.cer).sum::<f64>() / n;
        writeln!(
            sf,
            "{}\t{}\t{:.4}\t{:.4}\t{:.4}\t{:.4}",
            clean(cfg),
            rs.len(),
            ow,
            oc,
            cw,
            cc
        )?;
        println!(
            "{:<62} {:>8.1}% {:>8.1}% {:>8.1}% {:>8.1}%",
            cfg,
            ow * 100.0,
            cw * 100.0,
            oc * 100.0,
            cc * 100.0
        );
    }
    println!(
        "\nWrote {}",
        args.out.join("results-converted.tsv").display()
    );
    Ok(())
}

fn cmd_devices() -> Result<()> {
    let devices = audio::list_input_devices()?;
    if devices.is_empty() {
        println!("No input devices found.");
        return Ok(());
    }
    for d in devices {
        println!(
            "{}{} | {} Hz | {} ch | {}",
            if d.is_default { "* " } else { "  " },
            d.name,
            d.sample_rate,
            d.channels,
            d.sample_format
        );
    }
    Ok(())
}

fn cmd_record(args: RecordArgs) -> Result<()> {
    eprintln!(
        "Recording {:.1} s from {} ...",
        args.seconds,
        args.device.as_deref().unwrap_or("the default input device")
    );
    let rec = audio::record_fixed(args.device.as_deref(), args.seconds, 30.0)?;
    audio::write_wav_16k_mono(&args.out, &rec.samples)?;
    let level = audio::rms(&rec.samples);
    println!(
        "Saved {} ({:.2} s, 16 kHz mono, RMS {:.4}) from `{}` ({} Hz, {} ch)",
        args.out.display(),
        rec.duration_s,
        level,
        rec.device_name,
        rec.device_rate,
        rec.device_channels
    );
    if level < 0.002 {
        eprintln!("Warning: very quiet recording — check the microphone or input gain.");
    }
    Ok(())
}

struct Phrase {
    id: String,
    text: String,
    category: String,
    /// Optional per-phrase recording duration (4th TSV column); falls back to `--seconds`.
    seconds: Option<f32>,
}

fn load_phrases(path: &Path) -> Result<Vec<Phrase>> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read phrases `{}`", path.display()))?;
    let mut out = Vec::new();
    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 3 {
            bail!(
                "{}:{}: expected `id<TAB>text<TAB>category[<TAB>seconds]`",
                path.display(),
                lineno + 1
            );
        }
        let seconds = match cols.get(3).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(s) => Some(s.parse::<f32>().with_context(|| {
                format!("{}:{}: invalid seconds `{s}`", path.display(), lineno + 1)
            })?),
            None => None,
        };
        out.push(Phrase {
            id: cols[0].trim().to_string(),
            text: cols[1].trim().to_string(),
            category: cols[2].trim().to_string(),
            seconds,
        });
    }
    if out.is_empty() {
        bail!("no phrases found in `{}`", path.display());
    }
    Ok(out)
}

fn wait_for_enter() -> Result<()> {
    let mut line = String::new();
    let n = std::io::stdin().read_line(&mut line)?;
    if n == 0 {
        bail!("stdin closed; stopping");
    }
    Ok(())
}

fn cmd_record_set(args: RecordSetArgs) -> Result<()> {
    let phrases = load_phrases(&args.phrases)?;
    fs::create_dir_all(&args.out_dir)
        .with_context(|| format!("failed to create `{}`", args.out_dir.display()))?;
    let ref_base = args.references.parent().unwrap_or_else(|| Path::new("."));

    let mut recorded = 0usize;
    let mut skipped = 0usize;
    for phrase in &phrases {
        if let Some(cat) = &args.category
            && &phrase.category != cat
        {
            continue;
        }
        let wav_path = args.out_dir.join(format!("{}.wav", phrase.id));
        if wav_path.exists() && !args.force {
            skipped += 1;
            continue;
        }
        println!();
        println!("[{}] {}", phrase.category, phrase.id);
        if phrase.text.is_empty() {
            println!("  (silence clip — stay quiet)");
        } else {
            println!("  Say: {}", phrase.text);
        }
        let seconds = phrase.seconds.unwrap_or(args.seconds);
        println!("  Press Enter to record {:.1} s (Ctrl+C to stop)…", seconds);
        wait_for_enter()?;
        let rec = audio::record_fixed(args.device.as_deref(), seconds, 30.0)?;
        audio::write_wav_16k_mono(&wav_path, &rec.samples)?;
        let level = audio::rms(&rec.samples);
        println!(
            "  Saved {} ({:.2} s, RMS {:.4})",
            wav_path.display(),
            rec.duration_s,
            level
        );
        if level < 0.002 && !phrase.text.is_empty() {
            eprintln!("  Warning: very quiet recording — check the microphone.");
        }
        recorded += 1;
    }

    // Merge into references.tsv, keeping any existing entries not in the phrase list.
    let mut entries: HashMap<String, (String, String)> = HashMap::new();
    if args.references.is_file() {
        let existing = fs::read_to_string(&args.references)?;
        for line in existing.lines() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() || line.trim_start().starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() >= 2 {
                let category = cols
                    .get(2)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("uncategorized")
                    .to_string();
                entries.insert(
                    cols[0].trim().to_string(),
                    (cols[1].trim().to_string(), category),
                );
            }
        }
    }
    for phrase in &phrases {
        let wav_path = args.out_dir.join(format!("{}.wav", phrase.id));
        let rel = wav_path
            .strip_prefix(ref_base)
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|_| wav_path.clone());
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        entries.insert(rel_str, (phrase.text.clone(), phrase.category.clone()));
    }
    let mut keys: Vec<&String> = entries.keys().collect();
    keys.sort();
    let mut out = String::from(
        "# Phase 0a references. One line per recording: file<TAB>reference<TAB>category\n# Paths are relative to this file. Empty reference = silence clip.\n",
    );
    for key in keys {
        let (text, category) = &entries[key];
        out.push_str(&format!("{key}\t{text}\t{category}\n"));
    }
    fs::write(&args.references, out)
        .with_context(|| format!("failed to write `{}`", args.references.display()))?;
    println!();
    println!(
        "Recorded {recorded}, skipped {skipped} (already exist). Updated {}",
        args.references.display()
    );
    Ok(())
}

fn progress_printer(id: &str) -> impl FnMut(u64, u64) + '_ {
    let mut last_pct = u64::MAX;
    move |done, total| {
        let pct = done.saturating_mul(100).checked_div(total).unwrap_or(0);
        if pct != last_pct {
            last_pct = pct;
            eprint!(
                "\r  {id}: {pct:>3}% ({:.1}/{:.1} MB)",
                done as f64 / 1e6,
                total as f64 / 1e6
            );
            let _ = std::io::stderr().flush();
            if done >= total {
                eprintln!();
            }
        }
    }
}

fn cmd_models(cmd: ModelsCmd, models_dir: &Path) -> Result<()> {
    match cmd {
        ModelsCmd::List => {
            println!(
                "{:<22} {:<8} {:>10}  {:<16} FILE",
                "ID", "KIND", "SIZE", "SHA-256"
            );
            for m in models::MODELS {
                let kind = match m.kind {
                    ModelKind::Whisper => "whisper",
                    ModelKind::Vad => "vad",
                };
                let hash = if m.sha256.is_empty() {
                    "NOT PINNED".to_string()
                } else {
                    format!("{}…", &m.sha256[..12])
                };
                println!(
                    "{:<22} {:<8} {:>8.1} MB  {:<16} {}",
                    m.id,
                    kind,
                    m.size_bytes as f64 / (1024.0 * 1024.0),
                    hash,
                    m.file_name
                );
            }
            println!("\nModels directory: {}", models_dir.display());
            Ok(())
        }
        ModelsCmd::Download { ids, all } => {
            let specs: Vec<&ModelSpec> = if all {
                models::MODELS.iter().collect()
            } else {
                if ids.is_empty() {
                    bail!("pass one or more model ids, or --all");
                }
                ids.iter()
                    .map(|id| {
                        models::find_model(id)
                            .ok_or_else(|| anyhow::anyhow!("unknown model id `{id}`"))
                    })
                    .collect::<Result<Vec<_>>>()?
            };
            for spec in specs {
                if spec.sha256.is_empty() {
                    bail!(
                        "model `{}` has no pinned SHA-256 in the manifest yet; refusing to download",
                        spec.id
                    );
                }
                eprintln!("Checking {} ({})…", spec.id, spec.file_name);
                let path = models::download_model(spec, models_dir, progress_printer(spec.id))?;
                println!("OK {} -> {}", spec.id, path.display());
            }
            Ok(())
        }
        ModelsCmd::Verify { ids } => {
            if ids.is_empty() {
                bail!("pass one or more model ids");
            }
            let mut failed = false;
            for id in ids {
                let spec = models::find_model(&id)
                    .ok_or_else(|| anyhow::anyhow!("unknown model id `{id}`"))?;
                let path = models_dir.join(spec.file_name);
                match models::verify_file(&path, spec) {
                    Ok(()) => println!("OK   {id} ({})", path.display()),
                    Err(e) => {
                        failed = true;
                        println!("FAIL {id}: {e}");
                    }
                }
            }
            if failed {
                bail!("one or more models failed verification");
            }
            Ok(())
        }
    }
}

/// Resolve a model argument (id or path) to a verified local file.
fn resolve_model(arg: &str, models_dir: &Path) -> Result<PathBuf> {
    let direct = PathBuf::from(arg);
    if direct.is_file() {
        return Ok(direct);
    }
    if let Some(spec) = models::find_model(arg) {
        if spec.sha256.is_empty() {
            bail!(
                "model `{}` has no pinned SHA-256 in the manifest yet; refusing to use it",
                spec.id
            );
        }
        let path = models::download_model(spec, models_dir, progress_printer(spec.id))?;
        return Ok(path);
    }
    if arg.ends_with(".bin") || arg.contains('/') || arg.contains('\\') {
        bail!("model file `{arg}` does not exist");
    }
    bail!("unknown model id `{arg}`; run `models list` to see available ids");
}

fn resolve_vad(vad_model: &Option<PathBuf>, models_dir: &Path) -> Result<PathBuf> {
    if let Some(path) = vad_model {
        if !path.is_file() {
            bail!("VAD model `{}` does not exist", path.display());
        }
        return Ok(path.clone());
    }
    let spec = models::find_model("silero-v6.2.0")
        .ok_or_else(|| anyhow::anyhow!("silero-v6.2.0 missing from manifest"))?;
    Ok(models::download_model(
        spec,
        models_dir,
        progress_printer(spec.id),
    )?)
}

fn prompt_preset(name: &str) -> Result<Option<&'static str>> {
    match name {
        "none" => Ok(None),
        "roman" => Ok(Some(
            "Transcribe Hinglish speech in Roman script. Keep English words in English. Example: kal morning 10 baje meeting hai.",
        )),
        "devanagari" => Ok(Some(
            "यह हिंदी और अंग्रेज़ी की मिश्रित बोली है। उदाहरण: कल मॉर्निंग 10 बजे मीटिंग है।",
        )),
        "mixed" => Ok(Some(
            "Transcribe Hinglish speech. Write Hindi words in Devanagari and English words in Latin script. Example: कल morning 10 बजे meeting है.",
        )),
        "latin_english" => Ok(Some(
            "Transcribe Hinglish speech. Always write English words in Latin script with correct English spelling (for example: meeting, morning, sometimes, working, first time, logs, not). Write Hindi words in Devanagari. Example: कल morning 10 बजे meeting है.",
        )),
        "hinglish" => Ok(Some(
            "The speaker mixes Hindi and English. Write everything in Roman script with casual Hinglish spelling and keep English words in correct English spelling. Example: kal morning 10 baje meeting hai.",
        )),
        other => bail!(
            "unknown prompt preset `{other}` (expected none, roman, devanagari, mixed, latin_english, hinglish)"
        ),
    }
}

fn parse_beam(s: &str) -> Result<Option<u32>> {
    if s.eq_ignore_ascii_case("greedy") {
        Ok(None)
    } else {
        let n: u32 = s.parse().with_context(|| {
            format!("invalid beam setting `{s}` (expected `greedy` or an integer)")
        })?;
        if n == 0 {
            bail!("beam size must be >= 1");
        }
        Ok(Some(n))
    }
}

fn parse_on_off(s: &str) -> Result<bool> {
    match s.to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        other => bail!("invalid on/off value `{other}`"),
    }
}

fn cmd_run(args: RunArgs, models_dir: &Path) -> Result<()> {
    let model_path = resolve_model(&args.model, models_dir)?;
    let samples = wav::load_wav_16k_mono(&args.wav)?;

    let mut config = SttConfig::new(&model_path);
    config.language = args.language.clone();
    config.initial_prompt = args.prompt.clone();
    config.beam_size = args.beam;
    config.best_of = args.best_of;
    config.temperature = args.temperature;
    config.temperature_inc = args.temperature_inc;
    config.no_context = !args.context;
    config.suppress_nst = !args.no_suppress_nst;
    config.audio_ctx = args.audio_ctx;
    config.flash_attn = args.flash_attn;
    config.use_gpu = !args.cpu;
    config.n_threads = args.threads;
    config.single_segment = args.single_segment;
    if args.vad || args.vad_model.is_some() {
        let vad_path = resolve_vad(&args.vad_model, models_dir)?;
        config.vad = Some(VadConfig::new(vad_path));
    }

    let mut engine = SttEngine::new(config)?;
    let transcript = engine.transcribe(&samples)?;
    let stats = script::analyze(&transcript.text);
    let peak = mem::peak_rss_bytes();

    if args.json {
        let out = serde_json::json!({
            "model": args.model,
            "model_path": model_path.display().to_string(),
            "whisper_cpp_version": whisper_cpp_version(),
            "language": args.language,
            "prompt": args.prompt,
            "beam": args.beam,
            "suppress_nst": !args.no_suppress_nst,
            "no_context": !args.context,
            "vad": args.vad || args.vad_model.is_some(),
            "flash_attn": args.flash_attn,
            "audio_ctx": args.audio_ctx,
            "peak_rss_bytes": peak,
            "script": stats,
            "transcript": transcript,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        print_run_summary(&args, &model_path, &transcript, &stats, peak);
    }
    Ok(())
}

fn print_run_summary(
    args: &RunArgs,
    model_path: &Path,
    t: &Transcript,
    stats: &script::ScriptStats,
    peak: Option<u64>,
) {
    println!("model:        {} ({})", args.model, model_path.display());
    println!("whisper.cpp:  {}", t.whisper_cpp_version);
    println!(
        "settings:     language={} prompt={} beam={} suppress_nst={} no_context={} vad={} flash_attn={} audio_ctx={}",
        args.language,
        if args.prompt.is_some() {
            "custom"
        } else {
            "none"
        },
        args.beam
            .map(|b| b.to_string())
            .unwrap_or_else(|| "greedy".into()),
        !args.no_suppress_nst,
        !args.context,
        args.vad || args.vad_model.is_some(),
        args.flash_attn,
        args.audio_ctx
    );
    println!("audio:        {:.2} s", t.audio_duration_s);
    println!("elapsed:      {:.0} ms (RTF {:.2})", t.elapsed_ms, t.rtf);
    println!("peak RSS:     {:.1} MB", mem::mb(peak));
    println!(
        "script:       {} (devanagari words {}, latin words {}, mixed {}, devanagari chars {:.0}%, latin chars {:.0}%)",
        stats.script_label(),
        stats.devanagari_words,
        stats.latin_words,
        stats.mixed_words,
        stats.devanagari_char_ratio() * 100.0,
        stats.latin_char_ratio() * 100.0
    );
    if let Some(n) = t.vad_segments {
        println!("vad segments: {n}");
    }
    println!(
        "segments:     {} (max no_speech_prob {:.3}, min avg token prob {:.3})",
        t.segments.len(),
        t.max_no_speech_prob(),
        t.min_avg_token_prob()
    );
    println!("--- raw output ---");
    println!("{}", t.text);
}

#[derive(Debug, Clone)]
struct Reference {
    file: PathBuf,
    reference: String,
    category: String,
}

fn load_references(path: &Path) -> Result<Vec<Reference>> {
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read references `{}`", path.display()))?;
    let mut refs = Vec::new();
    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 2 {
            bail!(
                "{}:{}: expected `file<TAB>reference[<TAB>category]`",
                path.display(),
                lineno + 1
            );
        }
        let file = base.join(cols[0].trim());
        let reference = cols[1].trim().to_string();
        let category = cols
            .get(2)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("uncategorized")
            .to_string();
        refs.push(Reference {
            file,
            reference,
            category,
        });
    }
    if refs.is_empty() {
        bail!("no references found in `{}`", path.display());
    }
    Ok(refs)
}

#[derive(Debug, Clone, Serialize)]
struct Row {
    config_id: String,
    model: String,
    language: String,
    prompt: String,
    beam: String,
    suppress_nst: bool,
    vad: bool,
    file: String,
    category: String,
    reference: String,
    hypothesis: String,
    wer: f64,
    cer: f64,
    substitutions: usize,
    deletions: usize,
    insertions: usize,
    ref_words: usize,
    hyp_words: usize,
    elapsed_ms: f64,
    audio_duration_s: f64,
    rtf: f64,
    max_no_speech_prob: f32,
    min_avg_token_prob: f32,
    script_label: String,
    devanagari_char_ratio: f64,
    peak_rss_bytes: u64,
}

#[derive(Debug, Clone)]
struct Summary {
    config_id: String,
    model: String,
    language: String,
    prompt: String,
    beam: String,
    suppress_nst: bool,
    vad: bool,
    n: usize,
    mean_wer: f64,
    mean_cer: f64,
    p50_ms: f64,
    p95_ms: f64,
    mean_rtf: f64,
    max_peak_rss_bytes: u64,
    silence_total: usize,
    silence_hallucinations: usize,
    mean_devanagari_ratio: f64,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((p / 100.0) * (sorted.len() - 1) as f64).ceil() as usize;
    sorted[rank.min(sorted.len() - 1)]
}

fn cmd_matrix(args: MatrixArgs, models_dir: &Path) -> Result<()> {
    let refs = load_references(&args.references)?;
    let mut audio_cache: HashMap<PathBuf, Vec<f32>> = HashMap::new();
    for r in &refs {
        if !r.file.is_file() {
            bail!(
                "recording `{}` listed in references does not exist",
                r.file.display()
            );
        }
        let samples = wav::load_wav_16k_mono(&r.file)?;
        audio_cache.insert(r.file.clone(), samples);
    }

    let vad_model_path = if args.vad.iter().any(|v| parse_on_off(v).unwrap_or(false)) {
        Some(resolve_vad(&None, models_dir)?)
    } else {
        None
    };

    let mut rows: Vec<Row> = Vec::new();
    let mut summaries: Vec<Summary> = Vec::new();

    for model_arg in &args.models {
        let model_path = resolve_model(model_arg, models_dir)?;
        for language in &args.languages {
            for prompt_name in &args.prompts {
                let prompt = prompt_preset(prompt_name)?;
                for beam_name in &args.beams {
                    let beam = parse_beam(beam_name)?;
                    for sns_name in &args.suppress_nst {
                        let suppress_nst = parse_on_off(sns_name)?;
                        for vad_name in &args.vad {
                            let vad_on = parse_on_off(vad_name)?;
                            let config_id = format!(
                                "{}|{}|{}|{}|sns={}|vad={}{}{}{}",
                                model_arg,
                                language,
                                prompt_name,
                                beam.map(|b| b.to_string())
                                    .unwrap_or_else(|| "greedy".into()),
                                if suppress_nst { "on" } else { "off" },
                                if vad_on { "on" } else { "off" },
                                if args.audio_ctx != 0 {
                                    format!("|ac={}", args.audio_ctx)
                                } else {
                                    String::new()
                                },
                                if args.flash_attn { "|fa=on" } else { "" },
                                if args.cpu { "|cpu" } else { "" }
                            );
                            eprintln!("== {config_id}");

                            let mut config = SttConfig::new(&model_path);
                            config.language = language.clone();
                            config.initial_prompt = prompt.map(str::to_string);
                            config.beam_size = beam;
                            config.temperature_inc = args.temperature_inc;
                            config.suppress_nst = suppress_nst;
                            config.audio_ctx = args.audio_ctx;
                            config.flash_attn = args.flash_attn;
                            config.use_gpu = !args.cpu;
                            config.n_threads = args.threads;
                            if vad_on {
                                config.vad = Some(VadConfig::new(
                                    vad_model_path.clone().expect("vad path resolved"),
                                ));
                            }

                            let mut engine = SttEngine::new(config)?;
                            // Warm up on 1 s of silence: allocates compute buffers and compiles
                            // Vulkan pipelines so the first measured recording is not penalised
                            // by one-time startup cost.
                            let _ = engine.transcribe(&vec![0.0f32; 16_000]);
                            let mut config_rows = Vec::new();
                            for r in &refs {
                                let samples = &audio_cache[&r.file];
                                let t = engine.transcribe(samples)?;
                                let w = metrics::wer(&r.reference, &t.text);
                                let c = metrics::cer(&r.reference, &t.text);
                                let stats = script::analyze(&t.text);
                                let peak = mem::peak_rss_bytes().unwrap_or(0);
                                let row = Row {
                                    config_id: config_id.clone(),
                                    model: model_arg.clone(),
                                    language: language.clone(),
                                    prompt: prompt_name.clone(),
                                    beam: beam
                                        .map(|b| b.to_string())
                                        .unwrap_or_else(|| "greedy".into()),
                                    suppress_nst,
                                    vad: vad_on,
                                    file: r
                                        .file
                                        .file_name()
                                        .map(|s| s.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| r.file.display().to_string()),
                                    category: r.category.clone(),
                                    reference: r.reference.clone(),
                                    hypothesis: t.text.clone(),
                                    wer: w.wer,
                                    cer: c,
                                    substitutions: w.substitutions,
                                    deletions: w.deletions,
                                    insertions: w.insertions,
                                    ref_words: w.ref_words,
                                    hyp_words: w.hyp_words,
                                    elapsed_ms: t.elapsed_ms,
                                    audio_duration_s: t.audio_duration_s,
                                    rtf: t.rtf,
                                    max_no_speech_prob: t.max_no_speech_prob(),
                                    min_avg_token_prob: t.min_avg_token_prob(),
                                    script_label: stats.script_label().to_string(),
                                    devanagari_char_ratio: stats.devanagari_char_ratio(),
                                    peak_rss_bytes: peak,
                                };
                                config_rows.push(row);
                            }
                            summaries.push(summarize(&config_id, &config_rows));
                            rows.extend(config_rows);
                        }
                    }
                }
            }
        }
    }

    fs::create_dir_all(&args.out)
        .with_context(|| format!("failed to create output dir `{}`", args.out.display()))?;
    write_results_tsv(&args.out.join("results.tsv"), &rows)?;
    write_summary_tsv(&args.out.join("summary.tsv"), &summaries)?;
    write_report_md(&args.out.join("report.md"), &args, &summaries)?;

    println!(
        "\n{:<70} {:>7} {:>7} {:>8} {:>8} {:>6} {:>9} {:>7}",
        "config", "WER", "CER", "p50 ms", "p95 ms", "RTF", "peak MB", "sil.hall"
    );
    for s in &summaries {
        println!(
            "{:<70} {:>6.1}% {:>6.1}% {:>8.0} {:>8.0} {:>6.2} {:>9.1} {:>4}/{:<3}",
            s.config_id,
            s.mean_wer * 100.0,
            s.mean_cer * 100.0,
            s.p50_ms,
            s.p95_ms,
            s.mean_rtf,
            mem::mb(Some(s.max_peak_rss_bytes)),
            s.silence_hallucinations,
            s.silence_total
        );
    }
    println!("\nWrote {}", args.out.join("report.md").display());
    Ok(())
}

fn summarize(config_id: &str, rows: &[Row]) -> Summary {
    let n = rows.len().max(1);
    let mean_wer = rows.iter().map(|r| r.wer).sum::<f64>() / n as f64;
    let mean_cer = rows.iter().map(|r| r.cer).sum::<f64>() / n as f64;
    let mut times: Vec<f64> = rows.iter().map(|r| r.elapsed_ms).collect();
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p50_ms = percentile(&times, 50.0);
    let p95_ms = percentile(&times, 95.0);
    let mean_rtf = rows.iter().map(|r| r.rtf).sum::<f64>() / n as f64;
    let max_peak_rss_bytes = rows.iter().map(|r| r.peak_rss_bytes).max().unwrap_or(0);
    let silence_rows: Vec<&Row> = rows.iter().filter(|r| r.category == "silence").collect();
    let silence_total = silence_rows.len();
    let silence_hallucinations = silence_rows
        .iter()
        .filter(|r| !r.hypothesis.trim().is_empty())
        .count();
    let mean_devanagari_ratio =
        rows.iter().map(|r| r.devanagari_char_ratio).sum::<f64>() / n as f64;
    let first = &rows[0];
    Summary {
        config_id: config_id.to_string(),
        model: first.model.clone(),
        language: first.language.clone(),
        prompt: first.prompt.clone(),
        beam: first.beam.clone(),
        suppress_nst: first.suppress_nst,
        vad: first.vad,
        n: rows.len(),
        mean_wer,
        mean_cer,
        p50_ms,
        p95_ms,
        mean_rtf,
        max_peak_rss_bytes,
        silence_total,
        silence_hallucinations,
        mean_devanagari_ratio,
    }
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn write_results_tsv(path: &Path, rows: &[Row]) -> Result<()> {
    let mut f = fs::File::create(path)?;
    writeln!(
        f,
        "config_id\tmodel\tlanguage\tprompt\tbeam\tsuppress_nst\tvad\tfile\tcategory\treference\thypothesis\twer\tcer\tsubstitutions\tdeletions\tinsertions\tref_words\thyp_words\telapsed_ms\taudio_duration_s\trtf\tmax_no_speech_prob\tmin_avg_token_prob\tscript_label\tdevanagari_char_ratio\tpeak_rss_bytes"
    )?;
    for r in rows {
        writeln!(
            f,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.4}\t{:.4}\t{}\t{}\t{}\t{}\t{}\t{:.1}\t{:.2}\t{:.3}\t{:.4}\t{:.4}\t{}\t{:.4}\t{}",
            clean(&r.config_id),
            clean(&r.model),
            clean(&r.language),
            clean(&r.prompt),
            clean(&r.beam),
            r.suppress_nst,
            r.vad,
            clean(&r.file),
            clean(&r.category),
            clean(&r.reference),
            clean(&r.hypothesis),
            r.wer,
            r.cer,
            r.substitutions,
            r.deletions,
            r.insertions,
            r.ref_words,
            r.hyp_words,
            r.elapsed_ms,
            r.audio_duration_s,
            r.rtf,
            r.max_no_speech_prob,
            r.min_avg_token_prob,
            clean(&r.script_label),
            r.devanagari_char_ratio,
            r.peak_rss_bytes
        )?;
    }
    Ok(())
}

fn write_summary_tsv(path: &Path, summaries: &[Summary]) -> Result<()> {
    let mut f = fs::File::create(path)?;
    writeln!(
        f,
        "config_id\tmodel\tlanguage\tprompt\tbeam\tsuppress_nst\tvad\tn\tmean_wer\tmean_cer\tp50_ms\tp95_ms\tmean_rtf\tmax_peak_rss_mb\tsilence_total\tsilence_hallucinations\tmean_devanagari_char_ratio"
    )?;
    for s in summaries {
        writeln!(
            f,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.4}\t{:.4}\t{:.1}\t{:.1}\t{:.3}\t{:.1}\t{}\t{}\t{:.4}",
            clean(&s.config_id),
            clean(&s.model),
            clean(&s.language),
            clean(&s.prompt),
            clean(&s.beam),
            s.suppress_nst,
            s.vad,
            s.n,
            s.mean_wer,
            s.mean_cer,
            s.p50_ms,
            s.p95_ms,
            s.mean_rtf,
            mem::mb(Some(s.max_peak_rss_bytes)),
            s.silence_total,
            s.silence_hallucinations,
            s.mean_devanagari_ratio
        )?;
    }
    Ok(())
}

fn write_report_md(path: &Path, args: &MatrixArgs, summaries: &[Summary]) -> Result<()> {
    let mut f = fs::File::create(path)?;
    writeln!(f, "# Phase 0a raw ASR matrix")?;
    writeln!(f)?;
    writeln!(f, "- whisper.cpp: {}", whisper_cpp_version())?;
    writeln!(f, "- references: `{}`", args.references.display())?;
    writeln!(f, "- temperature_inc: {}", args.temperature_inc)?;
    writeln!(f, "- audio_ctx: {}", args.audio_ctx)?;
    writeln!(f, "- flash_attn: {}", args.flash_attn)?;
    writeln!(f, "- warm-up: 1 s of silence per config before measuring")?;
    writeln!(f)?;
    writeln!(
        f,
        "| Config | n | Mean WER | Mean CER | p50 ms | p95 ms | Mean RTF | Peak RSS MB | Silence hallucinations | Devanagari char ratio |"
    )?;
    writeln!(
        f,
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    )?;
    for s in summaries {
        writeln!(
            f,
            "| `{}` | {} | {:.1}% | {:.1}% | {:.0} | {:.0} | {:.2} | {:.1} | {}/{} | {:.0}% |",
            s.config_id.replace('|', "\\|"),
            s.n,
            s.mean_wer * 100.0,
            s.mean_cer * 100.0,
            s.p50_ms,
            s.p95_ms,
            s.mean_rtf,
            mem::mb(Some(s.max_peak_rss_bytes)),
            s.silence_hallucinations,
            s.silence_total,
            s.mean_devanagari_ratio * 100.0
        )?;
    }
    writeln!(f)?;
    writeln!(
        f,
        "WER/CER are computed on normalised text (NFC, lower-case, punctuation stripped, Devanagari digits mapped to ASCII). Raw Devanagari output compared against Roman references scores high WER by design; use the Devanagari char ratio and the per-row `results.tsv` to judge script behaviour. See `research/plan-review.md` for the evaluation methodology."
    )?;
    Ok(())
}
