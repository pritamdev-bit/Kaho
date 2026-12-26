# Phase 0a smoke test — 2026-12-25

First end-to-end runs of `hinglish-bench` on this machine, using whisper.cpp's public
`jfk.wav` sample (11.0 s, 16 kHz mono, English) as a pipeline check. This is **not** the
Hinglish test set; it only validates the tooling and gives rough numbers.

## Machine

- CPU: AMD Ryzen 5 7535HS with Radeon Graphics (6 cores / 12 threads)
- GPU: NVIDIA GeForce RTX 2050, 4096 MiB VRAM (driver 581.57)
- RAM: 16 GB
- whisper.cpp: 1.8.3 (vendored by `whisper-rs-sys` 0.15.0, locally patched — see below)

## CPU-only build (no GPU feature)

`jfk.wav`, 11.0 s, language `en`, greedy, `suppress_nst=true`, `no_context=true`.

| Model | Threads | flash_attn | audio_ctx | Elapsed | RTF | Peak RSS | Output |
| --- | ---: | --- | ---: | ---: | ---: | ---: | --- |
| `base-q8_0` | default (4) | off | 0 | 12.2 s | 1.11 | 280 MB | correct |
| `base-q8_0` | 8 | on | 0 | 8.65 s | 0.79 | 189 MB | correct |
| `base-q8_0` | 8 | on | 500 | 15.2 s | 1.38 | 164 MB | **truncated / wrong** |
| `small-q8_0` | default (4) | off | 0 | 42.8 s | 3.89 | 569 MB | correct |
| `small-q8_0` | 8 | on | 500 | 40.3 s | 3.66 | 396 MB | **garbage** |
| `small-q8_0` | 12 | on | 0 | 31.3 s | 2.84 | 432 MB | correct |
| `large-v3-turbo-q8_0` | 8 | on | 0 | 147.7 s | 13.42 | 1026 MB | correct |

## Vulkan build (RTX 2050, 4 GB VRAM)

Same sample and settings, threads 8, flash-attn on, `audio_ctx=0`.

| Model | Elapsed (steady state) | RTF | Peak RSS | Output |
| --- | ---: | ---: | ---: | --- |
| `base-q8_0` | 0.10–0.15 s | 0.01 | ~200 MB | correct |
| `small-q8_0` | 0.27 s | 0.02 | ~374 MB | correct |
| `medium-q8_0` | 0.55 s | 0.05 | ~921 MB | correct |
| `large-v3-turbo-q8_0` | 0.51 s | 0.05 | ~922–937 MB | correct |

Matrix smoke test (Vulkan, `base-q8_0` + `large-v3-turbo-q8_0`, `en`, VAD off vs on, 1 s
silence warm-up per config): all four configs scored WER 0% / CER 0%; p50 latency 93–97 ms
(base) and 511–550 ms (turbo); peak RSS 199–214 MB (base) and 937 MB (turbo).

## Observations

1. **GPU is essential for the turbo/large rows.** `large-v3-turbo-q8_0` went from RTF 13.4
   on CPU to RTF 0.05 on the RTX 2050 (~9.5× faster on the first run, ~290× in steady state).
   `base`/`small` remain usable on CPU for a small test set.
2. **First inference in a fresh process pays Vulkan pipeline compilation.** The first
   `large-v3-turbo-q8_0` run took 15.5 s; the next run in a new process took 0.5 s (driver
   shader cache). `small-q8_0` showed the same pattern (4.8 s first, 0.27 s after). The app
   must keep the 1 s silence warm-up at startup; the matrix does a warm-up per config so the
   first measured recording is not penalised.
3. **Built-in VAD does not reject silence; a standalone VAD gate does.** With `--vad`
   (whisper.cpp `FullParams::enable_vad`), a 2 s near-silent recording (RMS 0.0012) still
   decoded and produced a multilingual hallucination ("Français Indianlaugh…", avg token
   probability 0.083) in 51.7 s on CPU. whisper.cpp 1.8.3's `whisper_vad_filter` returns
   success with no segments and then decodes the original audio. Running
   `WhisperVadContext::segments_from_samples` first and rejecting 0-segment recordings gives
   empty output in 56 ms; `jfk.wav` with the same gate found 4 speech segments and
   transcribed correctly. `SttEngine` now does this standalone gate before `full()`.
4. **Recording works on this machine.** `hinglish-bench devices` lists the default Bluetooth
   headset (16 kHz mono f32) plus the Realtek array and a Kreo Owl mic (48 kHz stereo f32);
   `record` captured 2 s from both the 16 kHz headset and the 48 kHz stereo array (resampled
   to 16 kHz mono, ~1.99 s). Transient cpal `Xrun` errors are ignored; fatal errors are
   reported.
5. **Reducing `audio_ctx` is not a safe speed trick.** `--audio-ctx 500` on an 11 s clip
   produced garbage with `small-q8_0` and a truncated sentence with `base-q8_0`. Keep
   `audio_ctx = 0` unless a per-clip value is validated carefully.
6. **Peak RSS is well below the f16 README table** for quantised models on short audio
   (`base-q8_0` ~200 MB, `small-q8_0` ~374 MB, `large-v3-turbo-q8_0` ~937 MB), but longer
   clips and other GPU backends will change this; record it per run.
7. **whisper.cpp logs are silenced** via `whisper_rs::install_logging_hooks()` in
   `SttEngine::new`, keeping stdout clean and transcript text out of logs.
8. **Model manifest:** all eight pinned models (tiny/base/small/medium q8_0, large-v3-turbo
   q8_0/q5_0, large-v3-q5_0, silero-v6.2.0) downloaded and verified against locally computed
   SHA-256 hashes.

## Vulkan build notes (local environment)

- The Vulkan SDK was not installed system-wide (no admin). The SDK components were extracted
  from the LunarG installer into a local directory with `Include/vulkan` headers from
  KhronosGroup/Vulkan-Headers and a `vulkan-1.lib` generated from the system
  `vulkan-1.dll` exports. `scripts/build-vulkan.ps1` builds with `VULKAN_SDK` pointing there.
- Build uses `vcvars64.bat` + Ninja + `CARGO_TARGET_DIR=D:\t`: the default target path is too
  long for the nested `vulkan-shaders-gen` try_compile (MSVC 250-char object path limit), and
  the Visual Studio generator's nested try_compile failed with `C1083`.
- **Local patch:** whisper.cpp 1.8.3's shader generator passes `-O` to `glslc`; the newer
  `glslc` (1.4.370) rejects `_rte` shaders with "RoundingModeRTE execution mode must not be
  specified multiple times", so the generator silently skipped them and linking failed with
  32 unresolved `set_rows_*_rte_*` symbols. `vendor/whisper-rs-sys` (wired via
  `[patch.crates-io]`) skips `-O` for `_rte` shaders. Revisit when whisper.cpp/ggml is bumped.

## Next

- Record the real Hinglish test set (16 kHz mono WAV) and fill `crates/bench/references.tsv`.
- Run the Phase 0a matrix (models × language × prompt × VAD) and write the decision gate into
  `plan.md`.
