# Phase 0 accuracy lab (`hinglish-bench`)

CLI for the Phase 0a raw ASR matrix described in `plan.md` §5. It runs Whisper only (no
converter yet), prints the raw transcript, script mix, timing and peak memory, and can run a
matrix over `references.tsv` and write a report.

## Prerequisites

- Rust toolchain pinned in `rust-toolchain.toml` (≥ 1.94).
- CMake on `PATH` (needed to build whisper.cpp). On Windows, `pip install cmake` works.
- `libclang` for bindgen (needed by `whisper-rs-sys` on Windows). Either install LLVM or
  `pip install libclang` and set `LIBCLANG_PATH` to the directory containing `libclang.dll`.
- Models are downloaded by the tool into `./models` (or `$HINGLISH_MODELS_DIR`) and verified
  against the pinned SHA-256 in `crates/core/src/models.rs`.

## Build

```powershell
cargo build --release -p hinglish-bench
```

## Models

```powershell
# list pinned models
cargo run --release -p hinglish-bench -- models list

# download + verify one or more models
cargo run --release -p hinglish-bench -- models download small-q8_0 large-v3-turbo-q8_0 silero-v6.2.0

# verify already-downloaded models
cargo run --release -p hinglish-bench -- models verify small-q8_0
```

## Recordings

Record 30–100 short phrases in your normal speaking style as **16 kHz mono WAV** (16-bit PCM
or float). The CLI can record directly from your microphone and write the WAVs + `references.tsv`
for you:

```powershell
# list input devices (the default device is marked with *)
.\target\release\hinglish-bench.exe devices

# record one file (default device, 6 s)
.\target\release\hinglish-bench.exe record --out crates\bench\recordings\test.wav --seconds 6
.\target\release\hinglish-bench.exe record --out crates\bench\recordings\test.wav --seconds 6 --device "Realtek"

# record the whole phrase list (crates/bench/phrases.tsv, 41 phrases across 9 categories)
.\target\release\hinglish-bench.exe record-set
.\target\release\hinglish-bench.exe record-set --category silence
.\target\release\hinglish-bench.exe record-set --force --category short
```

`record-set` prints each phrase, waits for Enter, records for `--seconds` (default 6; a 4th
TSV column can override it per phrase — `long_*` uses 12 s), saves `recordings/<id>.wav`
(16 kHz mono 16-bit PCM, resampled from the device rate with rubato), and merges the entries
into `references.tsv`. Existing WAVs are skipped unless `--force` is passed. `phrases.tsv`
has columns `id<TAB>text<TAB>category[<TAB>seconds]`; edit it freely (the text column is the
ideal Roman Hinglish reference; leave it empty for silence clips). The recorder waits for the
first audio callback before counting the requested duration, so Bluetooth/WASAPI startup
latency does not shorten the WAV.

If you record with another app, convert to 16 kHz mono with ffmpeg and add the line to
`references.tsv` yourself:

```powershell
ffmpeg -i input.m4a -ar 16000 -ac 1 -c:a pcm_s16le crates/bench/recordings/phrase_001.wav
```

```text
# file	reference	category
recordings/phrase_001.wav	kal morning 10 baje meeting hai	short
recordings/phrase_002.wav	mera pull request review kar do	english_heavy
recordings/phrase_003.wav		 silence
```

Paths are relative to `references.tsv`. A reference may be empty for silence clips.

## Run one file

```powershell
cargo run --release -p hinglish-bench -- run --model small-q8_0 --wav crates/bench/recordings/phrase_001.wav --language hi
cargo run --release -p hinglish-bench -- run --model large-v3-turbo-q8_0 --wav phrase.wav --language en --prompt "Transcribe Hinglish speech in Roman script. Keep English words in English." --vad
cargo run --release -p hinglish-bench -- run --model small-q8_0 --wav phrase.wav --json
```

Useful flags: `--language hi|en|auto`, `--prompt`, `--beam N` (omit for greedy), `--best-of N`,
`--temperature-inc 0.0` (disables fallback), `--context`, `--no-suppress-nst`, `--audio-ctx N`,
`--flash-attn`, `--threads N`, `--single-segment`, `--vad` / `--vad-model PATH`.

## Run the matrix

```powershell
cargo run --release -p hinglish-bench -- matrix `
  --references crates/bench/references.tsv `
  --models small-q8_0,large-v3-turbo-q8_0 `
  --languages hi,en `
  --prompts none,roman `
  --beams greedy `
  --suppress-nst on `
  --vad off,on `
  --out crates/bench/report/phase0a
```

Outputs in `--out`:

- `results.tsv` — one row per (config, recording): reference, hypothesis, WER/CER, S/D/I,
  latency, RTF, no-speech probability, token probability, script label, Devanagari ratio, peak RSS.
- `summary.tsv` — per-config aggregates: mean WER/CER, p50/p95 latency, mean RTF, peak RSS,
  silence hallucination count, mean Devanagari ratio.
- `report.md` — a Markdown table of the summary.

WER/CER are computed on normalised text (NFC, lower-case, punctuation stripped, Devanagari
digits mapped to ASCII). Raw Devanagari output compared against Roman references scores high
WER by design; use the Devanagari ratio and `results.tsv` to judge script behaviour.

## Notes

- The engine uses one `WhisperContext` + one reused `WhisperState` and one `FullParams`
  template cloned per run (see `research/plan-review.md` §3.2 for why).
- `set_abort_callback_safe` is never used (unsound in whisper-rs 0.16.0).
- Models are loaded only after size + SHA-256 verification; the manifest refuses entries whose
  hash is not pinned.
