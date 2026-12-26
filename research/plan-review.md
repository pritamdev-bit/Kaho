# Research review of `plan.md` — improvements, security, memory management

- **Date:** 2026-12-25
- **Subject:** `plan.md` — Hinglish Voice Typing App (Tauri v2 + Rust, local Whisper, Roman-script output)
- **Method:** primary sources only — crate source on docs.rs/crates.io, upstream GitHub source at pinned commits, official docs (Tauri, Microsoft Learn, XDG portal, whisper.cpp, OpenAI Whisper), Hugging Face API/model cards, NVD. No blog posts were used as evidence.
- **Legend:** **[V]** verified in a primary source · **[E]** estimate or engineering inference · **[U]** unverified / open question
- **Versions checked on 2026-12-25:** `tauri` 2.13.1, `tauri-build` 2.8.1, `tauri-plugin-global-shortcut` 2.4.1, `tauri-plugin-single-instance` 2.5.5, `tauri-plugin-store` 2.5.1, `tauri-plugin-clipboard-manager` 2.5.0, `tauri-plugin-updater` 2.14.1, `global-hotkey` 0.11.0, `whisper-rs` 0.16.0, `whisper-rs-sys` 0.15.0 (vendors whisper.cpp **1.8.3**), `cpal` 0.18.2, `rubato` 5.1.1, `enigo` 0.6.1, `zeroize` 1.9.2, `arboard` 3.7.0, `tempfile` 3.27.0, `reqwest` 0.13.5, `rtrb` 0.4.1, `ringbuf` 0.6.1. Latest whisper.cpp release: **v1.9.6** (2026-11-23).

---

## 0. TL;DR — what to change first

| # | Priority | Finding | Action |
|---|---|---|---|
| 1 | **High** | `whisper-rs` 0.16.0 has a **soundness bug** in `FullParams::set_abort_callback_safe` (type-confused trampoline → UB) and **leaks memory on every call** to `set_language(Some(..))`, `set_initial_prompt`, `set_vad_model_path`, and the three `*_callback_safe` setters (no `Drop` for `FullParams`). | Do **not** call `set_abort_callback_safe`. Build one `FullParams` template at startup and `clone()` it per dictation; use a raw abort callback with your own panic-safe trampoline; report upstream. See §3.2. |
| 2 | **High** | Tauri v2 allows **all app-defined commands from every window by default** unless the app declares an ACL manifest. The "pill needs almost nothing" goal is not achieved by capabilities alone. | Add `tauri_build::AppManifest::new().commands(&[...])` in `build.rs` and grant commands per window in capabilities. See §2.3 S1. |
| 3 | **High** | `enigo` 0.6.1 maps `\n` → **Return** and `\t` → **Tab** on Windows (and handles newlines specially on macOS). The sanitiser is load-bearing, and it must also strip **bidi controls** (Trojan Source, CVE-2021-42574), zero-width chars, C0/C1/DEL and line separators. | Define an explicit allow-list sanitiser with property tests. See §2.3 S3. |
| 4 | **High** | Clipboard fallback leaks dictated text into Windows clipboard history / cloud sync unless the exclusion formats are set, and restoring can clobber a clipboard the user changed during the delay. | Use raw Win32 clipboard with `ExcludeClipboardContentFromMonitorProcessing` / `CanIncludeInClipboardHistory=0` / `CanUploadToCloudClipboard=0` and `GetClipboardSequenceNumber` before restoring. See §2.3 S2. |
| 5 | **High** | `whisper-rs-sys` 0.15.0 vendors whisper.cpp **1.8.3**; current is **1.9.6**. NVD lists 6 whisper.cpp CVEs (2025–2026), including an OOB read in `whisper_model_load` fixed in **1.9.5** (CVE-2026-110810). | Load only hash-verified official models, never user-supplied models in-process, track CVEs, and plan to bump/patch whisper.cpp. See §2.3 S5. |
| 6 | **Medium** | whisper.cpp publishes only **SHA-1** hashes in its models README; the plan's "hard-coded SHA-256" must be computed and pinned by us. | Compute SHA-256 for each pinned model file, verify after download and again before load. See §2.3 S6. |
| 7 | **Medium** | Phase 0 is circular: the bench "applies the converter" before the converter (Phase 1) exists, and its design depends on Phase 0's observations. `bench/` also cannot cleanly reuse modules inside the `src-tauri` binary crate. | Split Phase 0a (raw Whisper matrix) from 0b/1 (converter), and use a Cargo workspace with a Tauri-free `core` crate. See §1.1–1.2. |
| 8 | **Medium** | Concrete Hinglish-tuned Whisper models exist and are licensed for use: **Oriserve/Whisper-Hindi2Hinglish-Apex/Prime/Swift** (Apache-2.0, transformers format, Roman Hinglish output) and **shunyalabs/zero-stt-hinglish** (OpenRAIL, Whisper-medium). | Add them to the Phase 0 matrix and test `convert-h5-to-ggml.py` conversion. See §4.2. |
| 9 | **Medium** | whisper-rs 0.16.0 already exposes **Silero VAD** (`WhisperVadContext`, `FullParams::enable_vad`), and whisper.cpp documents concrete anti-hallucination settings (`-l` pinned, `-sns`, `-nf`, thresholds, VAD). The plan defers VAD to "later". | Use Silero VAD (864 KB model, MIT) from the start; replace the phrase-list-only hallucination filter with VAD + decoder thresholds + phrase list. See §4.3. |
| 10 | **Medium** | Several plan API guesses are outdated: `rubato` 5.x uses `Fft`/`Resampler`/`audioadapter` (not `FftFixedIn::new`), `cpal::Stream` **is** `Send + Sync` in 0.18, `enigo`'s method is `Keyboard::text`, `tauri-plugin-global-shortcut` does deliver `Released` on Windows/macOS/X11 (Windows via 10 ms polling), and `macOSPrivateApi` is a no-op since Tauri 2.12.1. | Update the plan's "verify" notes with the table in §5. |

---

## 1. Plan-level and structural improvements

### 1.1 Phase 0 has a circular dependency

`plan.md` §5 step 1 says the bench CLI "runs Whisper, applies the converter, and prints raw output, final output and timing", while §6 builds the converter *after* Phase 0 and says the converter design depends on what Phase 0 observes ("If Whisper outputs Devanagari, the converter must be the three-layer design"). You cannot measure the final pipeline before designing the converter, and you cannot design the converter before seeing Whisper's output script.

**Fix:** split the gate explicitly:

- **Phase 0a — raw ASR matrix.** Run Whisper only; record raw transcript, script mix (Devanagari vs Latin vs mixed), WER/CER against a script-aware reference, latency, peak RAM/VRAM, hallucination rate on silence/noise. Decide language mode, model shortlist, and whether a Hinglish-tuned model removes most of the converter.
- **Phase 0b / Phase 1 — converter.** Build the three-layer converter against the *observed* outputs, then re-run the same recordings end-to-end and record final WER/CER. Keep the Phase 0a raw outputs as fixtures for `transliterate/tests.rs`.

### 1.2 Use a Cargo workspace; `bench/` cannot cleanly reuse `src-tauri/src`

The directory tree puts `stt.rs` and `transliterate/` inside `src-tauri/src/` (a binary crate that depends on Tauri), yet `bench/Cargo.toml` is supposed to "reuse stt + transliterate modules". Path-importing modules out of a binary crate pulls Tauri and the WebView stack into the bench build and makes unit testing awkward.

**Recommended layout:**

```text
/ Cargo.toml                  # [workspace] members = ["crates/core", "crates/bench", "src-tauri"]
├── crates/core/              # NO Tauri dependency: audio, vad, stt, transliterate, sanitize, models, state machine
│   ├── data/                 # loanwords.tsv, hinglish_words.tsv (compiled in via include_str!)
│   └── src/...
├── crates/bench/             # Phase 0 CLI, depends only on core
├── src-tauri/                # thin shell: commands, tray, hotkey wiring, injector, history, settings
│   ├── data/                 # only seed data if not embedded; user_dictionary.json lives in app data dir at runtime
│   └── src/...
└── research/plan-review.md
```

Benefits: `cargo test -p hinglish-core` runs without Tauri/WebView/GTK; the state machine, sanitiser and converter become pure, fast tests; the bench and the app share exactly the same code path. Keep `injector.rs` in the app crate (it needs platform APIs) but keep its *policy* (sanitise, modifier wait, per-app choice) testable.

Also clarify `src-tauri/data/user_dictionary.json`: the tree comment says "runtime copy in app data dir". Seed dictionaries should be compiled in (`include_str!`) or copied once on first run; the runtime file must live under the per-user app data directory, never in the install directory.

### 1.3 Phase 0 matrix corrections (verified model facts)

- **`large-v3 (quantised)`**: the official GGML repo has `ggml-large-v3-q5_0.bin` (1,081,140,203 bytes) and `ggml-large-v3.bin` (3,095,033,483 bytes), but **no `large-v3-q8_0`** in the tree. `large-v3-turbo-q8_0.bin` does exist (874,188,075 bytes). Use real filenames in the matrix. [V] ([HF tree](https://huggingface.co/api/models/ggerganov/whisper.cpp/tree/main))
- **Model sizes (bytes, HF `ggerganov/whisper.cpp`, MIT):** [V]

| Model file | Size |
|---|---|
| `ggml-large-v3-turbo-q8_0.bin` | 874,188,075 (833.7 MiB) |
| `ggml-large-v3-turbo-q5_0.bin` | 574,041,195 (547.4 MiB) |
| `ggml-large-v3-turbo.bin` (f16) | 1,624,555,275 (1,549.3 MiB) |
| `ggml-large-v3-q5_0.bin` | 1,081,140,203 (1,031.1 MiB) |
| `ggml-large-v3.bin` (f16) | 3,095,033,483 (2,951.7 MiB) |
| `ggml-medium-q8_0.bin` | 823,369,779 (785.2 MiB) |
| `ggml-medium.bin` (f16) | 1,533,763,059 (1,462.7 MiB) |
| `ggml-small-q8_0.bin` | 264,464,607 (252.2 MiB) |
| `ggml-small.bin` (f16) | 487,601,967 (465.0 MiB) |
| `ggml-base-q8_0.bin` | 78.0 MiB |
| `ggml-tiny-q8_0.bin` | 41.5 MiB |

- **Hinglish fine-tunes**: add the concrete candidates in §4.2 (Oriserve Apex/Prime/Swift, shunyalabs zero-stt-hinglish) and AI4Bharat IndicWhisper (Devanagari, MIT) to the matrix. Note that whisper.cpp documents `convert-h5-to-ggml.py` for Hugging Face fine-tunes, so the Oriserve models are convertible in principle — test it in Phase 0. [V] ([whisper.cpp models README](https://github.com/ggml-org/whisper.cpp/blob/master/models/README.md))
- **Add a "silence/noise with prompt" row**: test the initial prompt against silence and noise, not only speech, because prompt leakage is a known failure mode (see §4.3).
- **Add a "VAD on/off" row** and record hallucination rate separately from WER.

### 1.4 Phase 1 converter hardening

The three-layer design is sound. Add these details:

1. **Unicode normalisation before lookup.** Normalise to NFC (`unicode-normalization` crate), strip ZWJ/ZWNJ (U+200C/U+200D) before dictionary matching, and handle decomposed nukta sequences (e.g. `क` + `़` vs `क़`). Whisper output can contain ZWJ/ZWNJ and combining marks. [E]
2. **Punctuation and digits.** Whisper emits Devanagari danda `।` (U+0964), curly quotes, and sometimes Devanagari digits. Define mappings: `।` → `.` (or drop, per punctuation setting), Devanagari digits `०-९` → `0-9`, typographic quotes/dashes → ASCII for typing compatibility. [E]
3. **Latin-token user dictionary.** The plan only applies the user dictionary to Devanagari words. In `en`/Roman-direct modes, names and jargon arrive as Latin text and are misspelled (`miting`, `deployement`). Allow optional Latin-token replacements too (case-insensitive, whole-word). [E]
4. **Validate dictionary entries on load.** Reject control characters, newlines, bidi controls, over-long entries; cap file size and entry count. The sanitiser runs after conversion anyway, but a corrupted dictionary should not be able to inject controls into the pipeline. [E]
5. **Data licensing.** If you seed dictionaries from external corpora, record the licence. Dakshina (romanisation lexicon, 12 South Asian languages) is CC BY-SA 4.0 — share-alike applies to derived data; Oriserve models are Apache-2.0; AI4Bharat Vistaar/IndicWhisper is MIT. [V] ([Dakshina README](https://github.com/google-research-datasets/dakshina), [Vistaar README](https://github.com/AI4Bharat/Vistaar))
6. **Spelling convention table.** The plan says "choose one convention and document it" for `ड़` and schwa deletion. Make this a checked-in table of golden pairs (e.g. `लड़का → ladka`, `कमल → kamal`, `नाम → naam`, `समझ → samajh`, `में → mein`, `नहीं → nahi`) so tests encode the convention rather than prose. [E]

### 1.5 Phase 2 audio and STT — concrete corrections

- **Real-time callback rules.** The cpal data callback runs on a dedicated high-priority audio thread ([cpal docs](https://docs.rs/crate/cpal/0.18.2/source/src/lib.rs)). Do not allocate, lock a `Mutex<Vec>`, log, resample, or emit Tauri events inside it. Push into a pre-allocated bounded SPSC ring buffer (`rtrb` 0.4.1 or `ringbuf` 0.6.1) or copy into a pre-allocated `Vec` guarded only by atomics. Do mono-downmix and resampling on the worker thread after capture stops. [V/E]
- **Cap the raw buffer, not just the resampled one.** 60 s at 48 kHz stereo f32 is **23.04 MB** before downmix/resampling; cap frames at `max_secs × device_rate` inside the callback so a missed release cannot grow memory. See §3.1.
- **`cpal` 0.18 API changed.** `build_input_stream` now takes `config: StreamConfig` by value and a `timeout: Option<Duration>`; `Stream` is `Send + Sync`; `play()` must be called before capture starts; `pause()` may return `UnsupportedOperation`; handle `ErrorKind::{DeviceChanged, DeviceNotAvailable, DeviceBusy, PermissionDenied, StreamInvalidated, HostUnavailable}` in the error callback and rebuild the stream. `default_input_device()` returns `Option`. [V] ([cpal traits.rs](https://docs.rs/crate/cpal/0.18.2/source/src/traits.rs))
- **Sample formats.** `SampleFormat` is `#[non_exhaustive]` and includes `I8/I16/I24/I32/I64/U8/U16/U24/U32/U64/F32/F64` and DSD variants. Handle at least `I16`, `I32`, `F32` (and `U16`/`I24` if cheap); reject DSD with a clear error. [V]
- **Trailing audio.** Stop capture ~200–300 ms after the PTT release event (hangover) and let VAD trim, otherwise the last word is clipped by release-event latency (Windows release detection alone can add up to ~10 ms polling plus message-loop delay). [E]
- **VAD is already available.** whisper-rs 0.16.0 exposes `WhisperVadContext` (`segments_from_samples`, `detect_speech`, `probabilities`) and `FullParams::{set_vad_model_path, enable_vad, set_vad_params}`. The Silero model is `ggml-silero-v6.2.0.bin` (885,098 bytes, MIT) from `ggml-org/whisper-vad`. Defaults: threshold 0.5, min speech 250 ms, min silence 100 ms, speech pad 30 ms, overlap 0.1 s. [V] ([whisper_vad.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_vad.rs), [HF tree](https://huggingface.co/api/models/ggml-org/whisper-vad/tree/main))
- **`rubato` 5.1.1 API changed.** It now uses `audioadapter` buffers and `Fft`/`FixedSync`/`Resampler`. For a recorded clip use `Resampler::process_all` (allocates output, trims resampler delay) or `process_all_into_buffer`; `process_into_buffer` is the allocation-free real-time path. Do not create a resampler sized to the whole clip. [V] ([rubato lib.rs](https://docs.rs/crate/rubato/5.1.1/source/src/lib.rs))
- **STT worker model.** One `WhisperContext` + one reused `WhisperState` on a dedicated worker thread, fed by a bounded channel of capacity 1 (drop/ignore new presses while busy). `WhisperContext::new_with_params` loads the model without state; `create_state()` allocates KV caches and decoder buffers once; `WhisperState::full` clears `result_all` and reuses state buffers on later calls. [V] ([whisper_ctx.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_ctx.rs), [whisper_state/mod.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_state/mod.rs), [whisper.cpp](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/whisper.cpp/src/whisper.cpp))
- **`FullParams` defaults you must override.** whisper.cpp defaults: `print_progress = true`, `print_timestamps = true`, `language = "en"`, `no_context = true`, `suppress_blank = true`, `suppress_nst = false`, `n_threads = min(4, hardware_concurrency)`, `temperature = 0.0`, `temperature_inc = 0.2`, `entropy_thold = 2.4`, `logprob_thold = -1.0`, `no_speech_thold = 0.6`, `greedy.best_of = 5`, `beam_size = -1`, `audio_ctx = 0`. Set print flags false, set language explicitly, set `suppress_nst(true)`, and benchmark `flash_attn` (whisper-rs default **false**; whisper.cpp CLI default **true**). [V] ([whisper.cpp defaults](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/whisper.cpp/src/whisper.cpp), [CLI README](https://github.com/ggml-org/whisper.cpp/blob/master/examples/cli/README.md))
- **Cancellation/timeout.** `whisper-rs`'s `set_abort_callback_safe` is unsound in 0.16.0 (see §3.2). If you need an abort deadline (you should — a hallucination loop must not hang the worker), implement a raw `set_abort_callback` trampoline that catches panics (`catch_unwind`) and returns `true` after a deadline or cancel flag. [V/E]
- **Model switch.** Drop the old `WhisperState`, then the old `WhisperContext`, before loading the new model; otherwise peak memory is old + new (e.g. ~2× a 2 GB-class model). Block dictation or show "Loading model" during the swap. [E]

### 1.6 Phase 3 shell and state machine

- **Hotkey handler thread.** The Tauri global-shortcut plugin installs a `GlobalHotKeyEvent` handler that runs **synchronously on the emitting thread** — the Windows message-loop thread / macOS main thread / X11 hotkey thread. The handler must only update state and send to the worker channel; never resample or run inference there. [V] ([global-hotkey lib.rs](https://github.com/tauri-apps/global-hotkey/blob/ca9f89a0d9cd19dd3fb1d2a35ee110d6b60c3dae/src/lib.rs), [plugin lib.rs](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/global-shortcut/src/lib.rs))
- **PTT release works, with caveats.** `global-hotkey` 0.11.0 emits `Released` on all three targets: Windows uses `RegisterHotKey` + `MOD_NOREPEAT` and a **10 ms timer polling `GetAsyncKeyState`**; macOS uses Carbon `kEventHotKeyPressed/Released`; X11 uses `XGrabKey` with XKB detectable auto-repeat and `KeyRelease`. Consequences: release latency up to ~10 ms plus message-loop delay on Windows; if the message loop is blocked, release detection stalls; the registered combo is consumed system-wide. [V] ([windows](https://github.com/tauri-apps/global-hotkey/blob/ca9f89a0d9cd19dd3fb1d2a35ee110d6b60c3dae/src/platform_impl/windows/mod.rs), [macos](https://github.com/tauri-apps/global-hotkey/blob/ca9f89a0d9cd19dd3fb1d2a35ee110d6b60c3dae/src/platform_impl/macos/mod.rs), [x11](https://github.com/tauri-apps/global-hotkey/blob/ca9f89a0d9cd19dd3fb1d2a35ee110d6b60c3dae/src/platform_impl/x11/mod.rs))
- **`Ctrl+Alt+Space` caveat.** On Windows, AltGr is delivered as Ctrl+Alt on many layouts, so a combo containing Ctrl+Alt can be triggered by AltGr+Space on layouts where that produces a character. Keep the combo rebindable, surface registration failure, and test on at least one AltGr layout. [E]
- **Cancel key.** "Add a hard cancel key (Esc) during transcribing" as a *global* shortcut would grab Esc from the foreground app (and `RegisterHotKey` consumes it). Use a chord (e.g. `Ctrl+Alt+Esc`), register it only while transcribing, and unregister on every exit path (success, error, cancel, quit). [E]
- **Single instance.** `tauri-plugin-single-instance` must be registered **first** ("plugins run in the order they were added… make sure that this plugin is registered first"). Its callback receives `argv`/`cwd` from the second instance — use it only to show the settings window; do not log or act on the arguments. [V] ([README](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/single-instance/README.md))
- **Pill window (verified on Windows).** Config fields `focus: false`, `focusable: false`, `visible: false`, `alwaysOnTop: true`, `skipTaskbar: true`, `decorations: false`, `transparent: true`, `shadow: false`, `resizable: false`. In tao, `focusable: false` sets `WS_EX_NOACTIVATE`, `focus: false` makes `show()` use `SW_SHOWNOACTIVATE`, and `set_ignore_cursor_events(true)` sets `WS_EX_TRANSPARENT | WS_EX_LAYERED`. `visibleOnAllWorkspaces` is unsupported on Windows. `macOSPrivateApi` is a **no-op since Tauri 2.12.1**. [V] ([config.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-utils/src/config.rs), [tao window_state.rs](https://github.com/tauri-apps/tao/blob/42e12a6b8b2aa4e08852be1379e46bd2564677bc/src/platform_impl/windows/window_state.rs))
- **Pill placement.** "Near the bottom of the primary monitor" is wrong on multi-monitor setups. Use `app.cursor_position()` + `app.monitor_from_point(x, y)` (or the foreground window's monitor) and position within `Monitor::work_area()` so the pill sits above the taskbar and respects DPI. [V] ([window/mod.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/src/window/mod.rs))
- **Tray.** Requires the `tray-icon` Cargo feature on `tauri`; Linux uses the `libappindicator` feature of `tray-icon`; tray click events are unsupported on Linux (menu still works). [V] ([Cargo.toml](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/Cargo.toml), [Tauri tray docs](https://v2.tauri.app/learn/system-tray/))
- **Quit path.** On tray Quit / exit: unregister shortcuts, stop and drop the capture stream, signal cancel, join the worker, zeroize buffers/history, drop state then context. Add an explicit `ShuttingDown`/`Exiting` guard so the state machine cannot inject after quit starts. [E]
- **State machine.** Add `LoadingModel`/`WarmingUp` (PTT before ready should show "not ready" or be ignored) and make transitions a pure enum with table-driven tests. Wrap the worker in `catch_unwind` and always return to `Idle` via an RAII guard. [E]

### 1.7 Phase 4 injection

- **Sanitise first, and strip more than control chars.** See §2.3 S3 for the exact character policy. `enigo` 0.6.1 Windows `text()` converts `\n` to Return and `\t` to Tab, skips `\r`, and errors on `\0`; macOS `fast_text` chunks by 20 chars and handles `\n`/`\r`/`\t` specially. [V] ([win_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/win/win_impl.rs), [macos_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/macos/macos_impl.rs))
- **`enigo` API.** `Enigo::new(&Settings::default())`, `Keyboard::text(&mut self, text: &str)`, `Keyboard::key(Key, Direction)`. Default feature is `x11rb`; `wayland` and `libei_smol`/`libei_tokio` are optional and the README calls them experimental with bugs. X11 has no fast-text path: `text()` falls back to per-character `Key::Unicode` with temporary keymap remapping. [V] ([enigo README](https://docs.rs/crate/enigo/0.6.1/source/README.md), [x11rb.rs](https://docs.rs/crate/enigo/0.6.1/source/src/linux/x11rb.rs))
- **Modifier wait.** Before typing/pasting, poll `GetAsyncKeyState` for Ctrl/Alt/Shift/Win (or use `enigo`'s `release_keys_when_dropped` only as a backstop) and wait bounded; do not rely on fixed sleeps. [E]
- **UIPI.** `SendInput` fails when blocked by UIPI, and Microsoft states "neither `GetLastError` nor the return value will indicate the failure was caused by UIPI blocking." `enigo` returns an error when `SendInput` inserts fewer events than requested, but cannot tell you it was UIPI. Pre-check the foreground window's integrity level before injecting and show a clear message. [V] ([SendInput docs](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput), [win_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/win/win_impl.rs))
- **Clipboard fallback.** See §2.3 S2. Also detect non-text clipboard content (image/file list) before overwriting and warn; only restore if the clipboard sequence number is unchanged; make delays configurable; never restore non-text data with a text-only backup. [V/E]
- **Undo.** Store not just the length but the foreground window identity (process id / window handle) at injection time; only send Backspaces if the same window is still foreground and within a short time window; zeroize and clear the history entry after undo, on focus change, and on quit. [E]
- **Per-app override and blocklist.** Resolve the foreground process name (Windows: `GetForegroundWindow` → `GetWindowThreadProcessId` → `QueryFullProcessImageNameW`; macOS: frontmost app; X11: `_NET_ACTIVE_WINDOW`/`_NET_WM_PID`) and apply the blocklist/override before injecting. [E]

### 1.8 Phase 5 UI and settings

- **Scratchpad privacy.** The scratchpad shows raw and converted transcripts. Keep it in memory only, clear it when the window hides/closes, never write it to `localStorage`/store, and render with `textContent` (never `innerHTML`). [E]
- **Settings validation.** Validate hotkey strings, device names, dictionary JSON (size cap, entry cap, character policy), max recording length bounds, and thresholds on load; fall back to defaults on corrupt files. `tauri-plugin-store`'s default permission set allows **all** store operations from the frontend — if the frontend does not need store access, do not grant it; prefer Rust-side access. [V] ([store permissions](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/store/permissions/default.toml))
- **Model manager.** Show file size, source URL, SHA-256 (short form), and licence; delete should remove the file and metadata; import of a local model should either require a known hash or clearly warn that an unverified model file is parsed by C++ code (see §2.3 S5). [E]
- **History.** Opt-in, off by default; bounded count/size; "clear history" zeroizes memory and deletes the file; document that history is stored in plaintext JSON in the app data dir unless encrypted. [E]

### 1.9 Phase 6 hardening and distribution

- **macOS `Info.plist`.** Tauri reads `src-tauri/Info.plist` (or `bundle.macOS.infoPlist`) and merges it. Add `NSMicrophoneUsageDescription` and `LSUIElement` (tray-only agent, no Dock icon). Accessibility is not a plist key; check with `AXIsProcessTrustedWithOptions` (enigo does this and prompts by default). [V] ([context.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-build/src/codegen/context.rs), [enigo Permissions.md](https://docs.rs/crate/enigo/0.6.1/source/Permissions.md))
- **Windows signing.** Tauri config supports `bundle.windows.{digestAlgorithm, certificateThumbprint, timestampUrl}` for code signing. Code signing is still required to reduce SmartScreen friction; document if unsigned. [V] ([config.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-utils/src/config.rs))
- **Updater (if ever added).** `tauri-plugin-updater` requires a `pubkey`; set `requireSignedVersion: true` (default is `false`; the source documents a downgrade attack where an unsigned endpoint response pairs an inflated version with an older signed artifact), never enable `dangerousInsecureTransportProtocol` / invalid-cert flags, and never grant updater permissions to the pill. Skipping auto-update for v1 is reasonable. [V] ([updater config.rs](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/updater/src/config.rs))
- **Licences/notices.** whisper.cpp MIT, whisper-rs Unlicense, Whisper weights MIT (`large-v3-turbo`) / Apache-2.0 (`large-v3`), Silero VAD MIT, Oriserve models Apache-2.0, shunyalabs OpenRAIL, AI4Bharat Vistaar MIT, Dakshina CC BY-SA 4.0, ydotool AGPLv3 (if you ever bundle it, AGPL obligations apply; shelling out to a user-installed binary is different from distributing it). [V]
- **CI.** `cargo test --locked`, `cargo clippy -- -D warnings`, `cargo fmt --check`, `cargo audit`, `cargo deny` (optional), `npm ci` with lockfile, GitHub Actions pinned by commit SHA, Windows runner mandatory, Linux/macOS compile-only until supported. [E]

### 1.10 Acceptance criteria and threat model

- **Add an explicit threat model section** (see §2.1) and make §13 measurable: record the Phase 0 latency budget, WER/CER targets, idle RSS with model loaded, and "RSS flat after 100 dictations" as pass/fail numbers.
- **Add security acceptance tests** beyond the current list: sanitiser property tests (no C0/C1/DEL/bidi/zero-width/line-separator survives), pill window cannot invoke settings/model commands (ACL test), clipboard restore skipped when sequence number changed, UIPI pre-check unit test, undo refuses when foreground window changed. [E]
- **Honest claims.** "100% local" is true for the app's own network use after model download, but the download reveals IP/time to the model host, and the WebView2 runtime is an OS component with its own update/telemetry behaviour outside your control. Phrase the claim as "the app makes no network requests after the one-time model download; audio and text never leave the machine." Also mention swap/hibernation and crash dumps as residual risks (§3.4). [E]

---

## 2. Security vulnerabilities and gaps

### 2.1 What the plan gets right

- Model download: fixed HTTPS URL, pinned hash, temp file → verify → rename, no user-supplied URLs. [V] (matches Microsoft/HF/whisper.cpp reality; see corrections in S5/S6)
- Shell-outs: `Command::new(..).args(..)` with no shell, `--` separator, stdin where supported. [V] (wtype supports stdin via `-`; ydotool does not for text — see S7)
- Mandatory sanitiser before injection; control characters/newlines are a real risk (enigo maps them to Return/Tab — S3).
- Audio in memory only; history opt-in; no transcript logging; single-instance; strict CSP; minimal capabilities; code signing; honest-claims row.
- Threat model the plan implies but does not state: same-user malware, admin/root, a compromised OS/WebView2, or a hardware keylogger are **out of scope**; the app can only raise the bar against a malicious model file, a network attacker on download, a compromised dependency, and accidental injection into the wrong window. State this explicitly so the mitigations are not oversold. [E]

### 2.2 Findings summary

| ID | Severity | Issue | Fix |
|---|---|---|---|
| S1 | **High** | App commands callable from every window by default; pill compromise reaches all backend commands | `AppManifest::commands` + per-window capabilities + window-label checks |
| S2 | **High** | Clipboard fallback leaks text into clipboard history/cloud sync; restore can clobber user clipboard | Win32 exclusion formats + `GetClipboardSequenceNumber` check |
| S3 | **High** | Sanitiser scope too narrow: bidi/zero-width/line-separator/Tab/CR not covered; enigo turns `\n`/`\t` into keys | Explicit character allow-list + property tests |
| S4 | **Medium-High** | UIPI failure is silent by design; plan says "show a clear message" without a detection mechanism | Pre-check foreground window integrity level |
| S5 | **Medium-High** | whisper.cpp 1.8.3 vendored; 6 CVEs in 2025–2026, one fixed in 1.9.5; model loader is C++ parser | Hash-verified models only; no user-supplied models in-process; track/bump whisper.cpp |
| S6 | **Medium** | whisper.cpp publishes SHA-1, not SHA-256; verify-at-download only | Compute/pin own SHA-256; verify again before load; atomic temp file |
| S7 | **Medium** | Wayland shell-outs: ydotool `type` takes argv (leaks via `/proc/<pid>/cmdline`), needs root `/dev/uinput`, AGPLv3; wtype needs wlroots protocol | wtype with stdin `-`; portal GlobalShortcuts on GNOME 48+/KDE; keep Wayland later |
| S8 | **Medium** | Bare `Esc` global cancel key steals Esc from foreground app | Chord + scoped registration + unregister on all paths |
| S9 | **Medium** | Undo sends Backspaces without checking focus | Store window identity + time window; zeroize history |
| S10 | **Medium** | macOS Accessibility permission is broad (keylogging/control); not documented | Document; check/prompt with `AXIsProcessTrustedWithOptions`; `LSUIElement` |
| S11 | **Medium** | CSP details: `connect-src ipc: http://ipc.localhost` required; `freezePrototype` off by default; `data:`/`blob:` in script-src bypasses nonces | Concrete CSP; enable `freezePrototype` after testing; consider isolation pattern |
| S12 | **Medium** | Supply chain: whisper-rs/whisper.cpp C++, many crates; CI/action pinning | `Cargo.lock`, `--locked`, `cargo audit/deny`, SHA-pinned Actions, `cargo vet` optional |
| S13 | **Medium** | Residual secrets: zeroize is best-effort; swap, hibernation, crash dumps; whisper state buffers not zeroed | Zeroize app buffers; drop state on quit; document residual risk |
| S14 | **Low-Medium** | Settings/dictionary tampering; scratchpad persistence; logs | Validate/limit JSON; sanitize dictionary outputs; clear scratchpad on hide; no transcript logs |
| S15 | **Low** | Updater downgrade risk if added later | `requireSignedVersion: true`, never dangerous flags, no updater permission for pill |

### 2.3 Detailed findings

#### S1 — Tauri app commands are allowed to every window by default (High)

Tauri's capabilities docs state: "By default, all commands that you registered in your app (using `tauri::Builder::invoke_handler`) are allowed to be used by all the windows and webviews of the app. To change that, consider using `AppManifest::commands`." The runtime source confirms the check: ACL is enforced on plugin commands, when the app defined an ACL manifest, or when the request is non-local. [V] ([capabilities docs](https://v2.tauri.app/security/capabilities/), [webview/mod.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/src/webview/mod.rs), [tauri-build acl.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-build/src/acl.rs))

**Impact:** the plan's "minimal capabilities per window (the pill needs almost nothing)" only restricts *plugin* commands. If the pill webview is ever compromised (e.g. via a future dependency or a rendering bug), it can call every `#[tauri::command]` you registered — model deletion, dictionary writes, settings changes, scratchpad reads.

**Fix:**
```rust
// src-tauri/build.rs
fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(
            tauri_build::AppManifest::new().commands(&[
                "get_status", "get_settings", "save_settings", /* ... */
            ]),
        ),
    )
    .unwrap();
}
```
Then grant only the commands each window needs in `capabilities/*.json` (`pill.json` gets no settings/model commands), and additionally check the calling window label inside sensitive commands. Keep plugin default permissions empty where the frontend does not call them: `global-shortcut` and `clipboard-manager` default to **no** permissions; `store` defaults to **all** operations. Register hotkeys and do clipboard work from Rust, not from the frontend. [V]

#### S2 — Clipboard fallback leaks and clobbers (High)

Microsoft documents three registered clipboard formats that control clipboard history and cloud sync: `ExcludeClipboardContentFromMonitorProcessing` (any data in this format excludes all formats from history and sync), `CanIncludeInClipboardHistory` (serialized DWORD 0/1), and `CanUploadToCloudClipboard` (serialized DWORD 0/1). [V] ([Clipboard Formats](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats))

`tauri-plugin-clipboard-manager` wraps `arboard` (`read_text`/`write_text`/`clear`) and has no API for these formats, so the plan's clipboard fallback as written will place dictated text into Windows clipboard history (and possibly cloud clipboard) on every paste. [V] ([clipboard-manager desktop.rs](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/clipboard-manager/src/desktop.rs))

Restoring the old clipboard after a fixed delay can overwrite something the user copied in the meantime. `GetClipboardSequenceNumber` increments whenever clipboard contents change; record it before writing and restore only if it is unchanged. [V] ([GetClipboardSequenceNumber](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getclipboardsequencenumber))

**Fix:** implement the Windows paste path with raw Win32 clipboard calls (or a small helper crate) that sets `CF_UNICODETEXT` plus the three exclusion formats; snapshot the sequence number; restore only if unchanged and only text; detect non-text clipboard content and warn; make delays configurable; document that clipboard managers other than the Windows built-in may still capture the text. On macOS/Linux, document equivalent limitations (macOS pasteboard history is third-party; X11 clipboard ownership semantics differ).

#### S3 — Sanitiser must cover bidi/zero-width/separator characters, not just C0 controls (High)

`enigo` 0.6.1 Windows `text()` explicitly turns `\n` into `Key::Return` and `\t` into `Key::Tab` (and errors on `\0`); macOS `fast_text` has special handling that types newlines/tabs. So a transcript containing a newline can press Enter in a terminal — the plan's stated risk is real and verified in source. [V] ([win_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/win/win_impl.rs), [macos_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/macos/macos_impl.rs))

Whisper output is model-generated text and can contain Unicode control characters. Bidi controls (U+202A–U+202E, U+2066–U+2069, U+200E/U+200F, U+061C) are the "Trojan Source" class (CVE-2021-42574) and can visually reorder injected text; zero-width characters (U+200B–U+200D, U+FEFF), line/paragraph separators (U+2028/U+2029), C1 controls (U+0080–U+009F), DEL (U+007F), and C0 controls (U+0000–U+001F, including `\t`, `\n`, `\r`) should never reach the injector. [V] ([trojansource.codes](https://trojansource.codes/))

**Fix:** sanitise to an explicit policy:
1. Normalise to NFC.
2. Replace `\n`, `\r`, `\t`, U+2028, U+2029 and other whitespace runs with a single space.
3. Drop all C0/C1 controls, DEL, bidi controls, zero-width chars, BOM, and any format characters (Unicode category `Cf`) except those you explicitly allow (none are needed for Roman Hinglish).
4. Map typographic quotes/dashes to ASCII if the typing path is layout-sensitive.
5. Collapse whitespace, trim, cap length (e.g. 2,000–5,000 chars or derived from max recording length).
6. Property-test: for arbitrary input, output contains no character outside the allowed set, and `enigo.text()` can never see `\n`, `\r`, `\t`, `\0`.

#### S4 — UIPI failure is silent; detect it before injecting (Medium-High)

Microsoft: "This function fails when it is blocked by UIPI. Note that neither `GetLastError` nor the return value will indicate the failure was caused by UIPI blocking." `enigo` returns an error if `SendInput` inserts fewer events than requested, with the message "they may have been blocked by UIPI", but it cannot distinguish UIPI from other causes. [V] ([SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput), [win_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/win/win_impl.rs))

**Fix:** before injecting, get `GetForegroundWindow()`, `GetWindowThreadProcessId()`, open the process token, read `TokenIntegrityLevel` (`GetTokenInformation`), and compare with the current process integrity level; if the target is higher, show "Cannot type into an elevated window" and skip injection. [V for APIs: [GetWindowThreadProcessId](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowthreadprocessid), [GetTokenInformation](https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-gettokeninformation), [TOKEN_INFORMATION_CLASS](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ne-winnt-token_information_class)]

#### S5 — whisper.cpp 1.8.3 is vendored; known CVEs and model-parser risk (Medium-High)

`whisper-rs-sys` 0.15.0 vendors whisper.cpp **1.8.3** (`project("whisper.cpp" VERSION 1.8.3)`), while upstream is at **v1.9.6** (2026-11-23). NVD lists six whisper.cpp CVEs (2025–2026): [V] ([NVD](https://nvd.nist.gov/), [whisper.cpp releases](https://github.com/ggml-org/whisper.cpp/releases/tag/v1.9.6))

| CVE | Score | Component | Note |
|---|---|---|---|
| CVE-2025-14569 | 5.3 | `examples/common-whisper.cpp` `read_audio_data` | Use-after-free; CLI example, not the library path |
| CVE-2026-10298 | 3.3 | `whisper_model_load` (ggml.c) | NULL deref, up to 1.8.2 |
| CVE-2026-17512 | 3.3 | `log_mel_spectrogram` | OOB read, 1.8.4-58; fix PR pending |
| CVE-2026-17513 | 3.3 | `ggml_ftype_to_ggml_type` | Reachable assertion |
| CVE-2026-110810 | 2.8 | `whisper_model_load` (`ttype`) | OOB read, up to 1.9.4; **fixed in 1.9.5** (commit `60c0be6`) |
| CVE-2026-150756 | 5.3 | `whisper_encode_internal` via whisper-server | OOB read, up to 1.9.6; server component not used here |

**Impact:** all model-loading CVEs require a crafted model file; the audio-path CVE requires crafted audio. The app only loads hash-pinned official models, so the practical risk is low — but the plan's "warn on local model import" would hand an arbitrary file to this C++ parser in-process.

**Fix:** (a) never load unverified/user-supplied models in-process — either reject them or require a known hash; (b) verify the pinned SHA-256 before every load; (c) track whisper-rs/whisper.cpp releases and bump when whisper-rs-sys updates (or vendor/patch whisper.cpp 1.9.5+ yourself); (d) keep `cargo audit`/`cargo deny` in CI; (e) note that whisper-rs's `WhisperContext::new_from_buffer_with_params` exists, but still parses the same C++ loader. [V]

#### S6 — Hash pinning: SHA-1 vs SHA-256, and verify at load (Medium)

whisper.cpp's `models/README.md` publishes 40-hex-character **SHA-1** hashes (e.g. `large-v3-turbo` `4af2b29d7ec73d781377bfd1758ca957a807e941`), not SHA-256, and the table does not cover every quantised file (e.g. `large-v3-turbo-q8_0`). [V] ([models README](https://github.com/ggml-org/whisper.cpp/blob/master/models/README.md))

**Fix:** compute SHA-256 yourself for every model you ship in the manifest, store it in a checked-in table (file name, byte size, SHA-256, source URL, licence), verify after download and again before loading (SHA-256 of ~1 GB is fast with hardware SHA extensions; measure it). Download to a temp file created in the destination directory with `tempfile`/`create_new` (no symlink race), enforce a maximum size, follow only HTTPS, and atomically rename after verification. [E]

#### S7 — Wayland shell-outs and portal status (Medium)

- **wtype** reads text from stdin when `-` is passed (`echo everything | wtype -d 12 -`), which avoids leaking the transcript through argv/`/proc/<pid>/cmdline`. It requires the `virtual-keyboard-unstable-v1` Wayland protocol, which wlroots-based compositors provide but GNOME/KDE do not. [V] ([wtype README](https://github.com/atx/wtype/blob/master/README.md))
- **ydotool** requires the `ydotoold` daemon with access to `/dev/uinput` ("usually requires root permissions"); `type` takes the string as an argument, so the transcript is visible in the process list to other same-user processes; it is **AGPLv3**. [V] ([ydotool README](https://github.com/ReimuNotMoe/ydotool/blob/master/README.md))
- **Global shortcuts portal**: `org.freedesktop.portal.GlobalShortcuts` v2 has `Activated` and `Deactivated` signals (press/release semantics exist in the spec). GNOME's portal backend added GlobalShortcuts in `xdg-desktop-portal-gnome` 48 (announced Feb 2025); KDE supports v2; Hyprland lists it but ignores `preferred_trigger` and requires manual binding; wlroots/COSMIC backends do not list it. [V for spec and GNOME 48; secondary for KDE/Hyprland/wlroots] ([portal docs](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html), [GNOME TWIG #189](https://thisweek.gnome.org/posts/2025/02/twig-189/))
- **Fix:** keep Wayland as a later milestone; when you get there, prefer the portal for shortcuts (user chooses the key; `preferred_trigger` is only a hint) and wtype-via-stdin or libei for injection; never pass transcript text in argv; document the `/dev/uinput` risk if ydotool is offered.

#### S8 — Cancel key (Medium)

Registering bare `Esc` globally (even temporarily) consumes Esc for the foreground app while registered, and `RegisterHotKey` has no "pass-through" mode. Use a chord such as `Ctrl+Alt+Esc`, register it only during `Recording`/`Transcribing`, and unregister in a `Drop` guard so panics/errors cannot leave it registered. [E]

#### S9 — Undo (Medium)

Backspaces are destructive if focus moved. Store `(window_handle/process_id, char_count, timestamp)` at injection; before undoing, verify the same window is foreground and the timestamp is recent; otherwise show "cannot undo safely". Zeroize the stored text/length entry after undo, on focus change, and on quit. [E]

#### S10 — macOS Accessibility (Medium)

`enigo` checks `AXIsProcessTrustedWithOptions` and prompts by default (`Settings::open_prompt_to_get_permissions = true`). Accessibility permission lets an app read keystrokes and control other apps — document this clearly, and add `NSMicrophoneUsageDescription` + `LSUIElement` to `Info.plist`. [V] ([enigo Permissions.md](https://docs.rs/crate/enigo/0.6.1/source/Permissions.md), [macos_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/macos/macos_impl.rs))

#### S11 — CSP and frontend hardening (Medium)

Tauri injects nonces/hashes into `script-src`/`style-src` at compile time when `dangerousDisableAssetCspModification` is false (default); the CSP is only active if you set it. The docs' example includes `"connect-src": "ipc: http://ipc.localhost"`, and warn that allowing `data:`/`blob:` in `script-src` bypasses nonce/hash protection. `freezePrototype` defaults to **false** (enable it if your frontend tolerates it); `pattern: "isolation"` is available for a sandboxed IPC validation layer. [V] ([CSP docs](https://v2.tauri.app/security/csp/), [config.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-utils/src/config.rs), [manager/mod.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/src/manager/mod.rs))

**Suggested CSP:** `default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src ipc: http://ipc.localhost; object-src 'none'; base-uri 'none'; frame-src 'none'` (adjust for Vite's dev CSP via `devCsp`). Do not enable `withGlobalTauri`; keep devtools off in release; never render transcript/error/dictionary text with `innerHTML`.

#### S12 — Supply chain (Medium)

Commit `Cargo.lock`, build with `--locked`, run `cargo audit` (and optionally `cargo deny` for licences/advisories), pin GitHub Actions by commit SHA, use `npm ci` with a committed lockfile, and pin the Rust toolchain (`rust-toolchain.toml`; Tauri plugins currently require Rust ≥ 1.94). `cargo vet`/`cargo crev` are optional for reviewing new dependencies. [V for plugin MSRV: plugin READMEs state "requires a Rust version of at least 1.94"]

#### S13 — Residual secrets (Medium)

`zeroize` 1.9.2 zeroes the full capacity of `Vec`/`String` and provides `Zeroizing<Z>`, but its docs warn that copies may exist from reallocation, moves, stack spills, and the allocator; it cannot control swap, hibernation, or crash dumps. whisper.cpp's `whisper_free_state`/`whisper_free` free without zeroing, and segment text lives in state buffers until the next `full()` or state drop. [V] ([zeroize lib.rs](https://docs.rs/crate/zeroize/1.9.2/source/src/lib.rs), [whisper.cpp](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/whisper.cpp/src/whisper.cpp))

**Fix:** use `Zeroizing<Vec<f32>>`/`Zeroizing<String>` for capture buffers, resampled audio, raw/final transcripts, clipboard backup, and history; drop state/context on quit; avoid `String` copies where practical (borrow segments, build output once); document swap/crash-dump/hibernation as residual risk. On Linux, `madvise(MADV_DONTDUMP)` is an optional hardening; on Windows, WER crash dumps are a residual risk. [E]

#### S14 — Settings, dictionary, scratchpad, logs (Low-Medium)

Validate and size-limit JSON on load; sanitise dictionary outputs; keep scratchpad in memory and clear on hide; never log transcripts/audio/prompts (disable whisper.cpp's `print_progress`/`print_timestamps`, which default to true); avoid `println!`/`dbg!` of text; if you add file logging, log levels/events only, never content. [V for whisper.cpp print defaults]

#### S15 — Updater (Low, future)

If auto-update is added later: `pubkey` is mandatory, set `requireSignedVersion: true` to block downgrade-to-older-signed-artifact attacks described in the plugin source, never enable `dangerousInsecureTransportProtocol` or invalid-cert flags, and do not grant updater permissions to the pill. [V] ([updater config.rs](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/updater/src/config.rs))

---

## 3. Memory management

### 3.1 Numbers: models, RAM/VRAM, audio buffers

**Model weights on disk** (HF `ggerganov/whisper.cpp`, exact bytes in §1.3). [V]

**whisper.cpp README memory usage table (f16 models):** [V] ([README](https://github.com/ggml-org/whisper.cpp/blob/master/README.md))

| Model | Disk | Runtime memory |
|---|---|---|
| tiny | 75 MiB | ~273 MB |
| base | 142 MiB | ~388 MB |
| small | 466 MiB | ~852 MB |
| medium | 1.5 GiB | ~2.1 GB |
| large | 2.9 GiB | ~3.9 GB |

The gap between disk and runtime is the `whisper_state` (KV caches, logits buffer, decoder buffers, compute graph buffers). Quantisation shrinks weights but not state buffers proportionally, so **estimate** (must be measured in Phase 0): [E]

| Model | Weights | Estimated peak RSS (CPU) |
|---|---|---|
| `small-q8_0` | 264 MB | ~0.7–0.9 GB |
| `medium-q8_0` | 823 MB | ~1.6–1.9 GB |
| `large-v3-turbo-q8_0` | 874 MB | ~2.0–2.5 GB |
| `large-v3-turbo` f16 | 1.62 GB | ~2.8–3.3 GB |
| `large-v3-q5_0` | 1.08 GB | ~2.5–3.0 GB |

On a 16 GB laptop, 1–2.5 GB is acceptable. On a **4 GB VRAM** GPU, f16 turbo/large weights plus compute buffers may exceed 4 GB; benchmark q8_0/q5_0 or small/medium on that class and record peak VRAM in Phase 0. [E]

**Audio buffers (exact):** [E, arithmetic]

| Buffer | Size |
|---|---|
| 60 s @ 48 kHz stereo f32 (raw capture) | 23.04 MB |
| 60 s @ 48 kHz mono f32 | 11.52 MB |
| 60 s @ 16 kHz mono f32 (Whisper input) | 3.84 MB |
| 120 s @ 48 kHz stereo f32 | 46.08 MB |

Pre-allocate the raw capture buffer for `max_secs × device_rate × channels`; enforce the cap in the audio callback; resample on the worker thread; zeroize and drop after transcription. Do not let a `Vec` grow on demand in the callback.

### 3.2 whisper-rs 0.16.0 memory and soundness issues (verified in source)

1. **`FullParams` has no `Drop`.** `set_language(Some(..))`, `set_initial_prompt`, and `set_vad_model_path(Some(..))` each call `CString::into_raw()` and never free it. The three `*_callback_safe` setters box closures with `Box::into_raw` and set their `*_callback_safe` field to `None`, so the closure is never freed either. Building a fresh `FullParams` per dictation leaks a little memory every time (prompt string + language + closure boxes). [V] ([whisper_params.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_params.rs))
2. **`set_abort_callback_safe` is unsound.** It stores `Box<Box<dyn FnMut() -> bool>>` as `user_data` but installs `trampoline::<F>` where `F` is the concrete closure type, then casts `user_data` to `*mut F` and calls it — a type-confused call (undefined behaviour). The progress and segment callbacks use the correct `Box<dyn FnMut(..)>` type; the abort one does not. [V] ([whisper_params.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_params.rs))
3. **`WhisperVadContext::new`** also leaks the model-path `CString` (`into_raw`, never freed in `Drop`). One-time per context, but avoid recreating VAD contexts per dictation. [V] ([whisper_vad.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_vad.rs))
4. **Callbacks are not panic-safe.** The safe-callback trampolines call the Rust closure inside `extern "C"` functions without `catch_unwind`; a panic unwinds across FFI (abort/UB). Keep callbacks trivial and panic-free. [V]
5. **State/context lifecycle.** `WhisperContext::new_with_params` calls `whisper_init_from_file_with_params_no_state`; `create_state()` calls `whisper_init_state` (allocates KV caches, logits, batch, decoder buffers); `WhisperState::drop` calls `whisper_free_state`; `WhisperInnerContext::drop` calls `whisper_free`. `whisper_full_with_state` clears `result_all` at the start and reuses state buffers on later calls. Neither free function zeroes memory. [V] ([whisper_ctx.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_ctx.rs), [whisper_ctx_wrapper.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_ctx_wrapper.rs), [whisper.cpp](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/whisper.cpp/src/whisper.cpp))

**Recommended pattern:**

```rust
// Once at startup (on the STT worker thread):
let ctx = WhisperContext::new_with_params(&model_path, ctx_params)?;
let mut state = ctx.create_state()?;
let mut template = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
template.set_language(Some("hi"));
template.set_initial_prompt(PROMPT);          // once
template.set_suppress_nst(true);
template.set_print_progress(false);
template.set_print_timestamps(false);
// raw abort callback with catch_unwind, if needed — NOT set_abort_callback_safe

// Per dictation:
let params = template.clone();                 // copies raw pointers; no new leaks
state.full(params, &audio)?;
let text: String = state
    .as_iter()
    .filter_map(|s| s.to_str_lossy().ok())
    .collect();
```

Report the leaks and the abort-callback bug upstream (whisper-rs is on Codeberg: `codeberg.org/tazz4843/whisper-rs`). [V for repo URL in Cargo.toml]

### 3.3 Recommended memory architecture and budgets

- **One context, one state, one worker thread.** Never create a state per dictation. Keep `WhisperState` on the worker thread even though it is `Send + Sync` (unsafe impls). [V/E]
- **Bounded queue of 1.** Use `std::sync::mpsc::sync_channel(1)` or a custom slot; drop/ignore new presses while transcribing/injecting. No unbounded channels. [E]
- **Model switch order:** drop `state` → drop `ctx` → load new `ctx` → create new `state` → warm up. Otherwise peak = old + new. [E]
- **Warm-up:** one inference on ~1 s of silence at startup (discard output) to allocate compute buffers and warm GPU shaders; do it on the worker thread and expose a `WarmingUp` state. [E]
- **Tauri events:** emit RMS levels to the pill only (`emit_to("pill", ...)`) at ~20 Hz with a tiny payload; stop emitting when the pill is hidden; never emit transcript text to the settings window. [E]
- **Logging:** whisper.cpp prints progress/timestamps to stderr by default — disable via `set_print_progress(false)`/`set_print_timestamps(false)` and install log hooks if needed; never log transcript content. [V/E]
- **Budgets to record in Phase 0 and assert in Phase 6:** idle RSS with model loaded; peak RSS during a 5 s and a 60 s dictation; peak VRAM; RSS after 100 dictations (should be flat within noise); model load time; time to first token. [E]

### 3.4 Zeroization and residual risk

- Use `Zeroizing<Vec<f32>>` for raw capture, mono, and 16 kHz buffers; `Zeroizing<String>` for raw transcript, converted output, clipboard backup, and history entry. `Vec::clear()` alone keeps capacity and does not zero. [V] ([zeroize](https://docs.rs/crate/zeroize/1.9.2/source/src/lib.rs))
- Zeroize before drop on every path (success, error, cancel, timeout, quit). Use RAII wrappers so panics/early returns still zeroize.
- whisper.cpp state buffers (mel, KV cache, `result_all` text) are not zeroed by `whisper_free_state`; they are overwritten on the next `full()` and freed on state drop. Treat them as residual risk and document it. [V]
- Swap/hibernation, crash dumps (Windows WER, Linux core), and allocator copies are outside the app's control; state this honestly in the privacy section. [E]

### 3.5 Leak-testing protocol

1. Warm up, record baseline Private Working Set / `VmRSS`.
2. Run 100 dictations of varying length (including 60 s max-length clips and repeated cancel/timeout paths).
3. Measure again after each 10; expect flat after warm-up. Any monotonic growth indicates a leak (check `FullParams` usage, event listeners, history, Tauri windows).
4. Tools: Windows Task Manager / `Get-Process` (`WorkingSet64`, `PrivateMemorySize64`), `dhat` crate in debug builds, heaptrack (Linux), Instruments (macOS). [E]

---

## 4. Accuracy and Phase 0 research findings

### 4.1 Whisper Hindi baseline (from the Whisper paper)

The Whisper paper (arXiv:2212.04356, Dec 2022) reports Hindi WER (Devanagari references, so not directly Hinglish Roman WER): [V] ([paper](https://arxiv.org/abs/2212.04356), tables via [ar5iv](https://ar5iv.labs.arxiv.org/html/2212.04356))

| Model | Common Voice 9 Hindi WER | FLEURS Hindi WER |
|---|---|---|
| tiny | 108.3 | 102.3 |
| base | 106.5 | 101.1 |
| small | 43.6 | 38.4 |
| medium | 31.5 | 26.8 |
| large (v1) | 25.0 | 26.9 |
| large-v2 | 21.9 | 21.5 |

Takeaways: tiny/base are unusable for Hindi; small is the minimum viable CPU model; medium/large are much better. `large-v3` and `large-v3-turbo` are **not** in the paper — the plan is right to benchmark them. OpenAI's README says turbo is "an optimized version of `large-v3` that offers faster transcription speed with a minimal degradation in accuracy" and is not trained for translation. [V] ([Whisper README](https://github.com/openai/whisper/blob/main/README.md))

### 4.2 Hinglish-tuned models worth adding to Phase 0

| Model | Base | Licence | Output | Reported WER (vendor) | Format |
|---|---|---|---|---|---|
| [Oriserve/Whisper-Hindi2Hinglish-Apex](https://huggingface.co/Oriserve/Whisper-Hindi2Hinglish-Apex) | `openai/whisper-large-v3-turbo` | Apache-2.0 | Roman Hinglish | FLEURS hi 29.79 · CV20 hi 35.96 · Indic-Voices 47.64 | Transformers (safetensors) |
| [Oriserve/Whisper-Hindi2Hinglish-Prime](https://huggingface.co/Oriserve/Whisper-Hindi2Hinglish-Prime) | `openai/whisper-large-v3` | Apache-2.0 | Roman Hinglish | 28.68 · 32.43 · 60.82 | Transformers |
| [Oriserve/Whisper-Hindi2Hinglish-Swift](https://huggingface.co/Oriserve/Whisper-Hindi2Hinglish-Swift) | `openai/whisper-base` | Apache-2.0 | Roman Hinglish | 35.09 · 38.65 · 65.21 | Transformers |
| [shunyalabs/zero-stt-hinglish](https://huggingface.co/shunyalabs/zero-stt-hinglish) | `openai/whisper-medium` | OpenRAIL | mixed-script Hinglish | not stated in card | Transformers |
| AI4Bharat IndicWhisper (Vistaar) | Whisper fine-tune | MIT | Devanagari | Hindi avg 13.6 across Vistaar benchmarks | not distributed as GGML (conversion untested) |

Sources: HF model cards/API and [Oriserve GitHub README](https://github.com/OriserveAI/Whisper-Hindi2Hinglish/blob/main/README.md), [Vistaar README](https://github.com/AI4Bharat/Vistaar). [V] WER numbers are vendor-reported on Hinglish text and are not directly comparable to the paper's Devanagari WER; treat them as a shortlist signal, not proof.

**Why this matters:** Apex/Prime/Swift output Roman Hinglish natively, which is exactly the plan's goal and could remove most of the converter risk (the converter would still be needed for `hi`-mode fallback and for dictionary fixes). They are Apache-2.0 and in Transformers format; whisper.cpp documents `convert-h5-to-ggml.py` for HF fine-tunes, so test conversion in Phase 0. Swift (base-size) is attractive for CPU-only laptops if its accuracy holds on your own recordings. [V for conversion script; U for whether these specific checkpoints convert cleanly]

### 4.3 Decoding and anti-hallucination settings (verified)

whisper.cpp's CLI README has a dedicated section on non-speech hallucinations (#1724): pin the language (`-l`), use `-sns`/`--suppress-nst`, disable temperature fallback (`-nf`), tighten `-et`/`-lpt`, use VAD (`--vad` + `--vad-model`), and as a last resort `--suppress-regex`. [V] ([CLI README](https://github.com/ggml-org/whisper.cpp/blob/master/examples/cli/README.md))

whisper-rs equivalents: `set_language(Some("hi"))` (never leave `None`/`"auto"` for dictation), `set_suppress_nst(true)`, `set_temperature_inc(0.0)` (or `set_no_context`/fallback tuning), `set_entropy_thold`, `set_logprob_thold`, `set_no_speech_thold`, `set_vad_model_path(Some(path))` + `enable_vad(true)` + `set_vad_params(WhisperVadParams)`. `no_context` already defaults to `true` in whisper.cpp 1.8.3. [V] ([whisper_params.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_params.rs), [whisper.cpp defaults](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/whisper.cpp/src/whisper.cpp))

**Built-in VAD pitfall (verified in whisper.cpp 1.8.3 source and by smoke test):** `FullParams::enable_vad(true)` + `set_vad_model_path` only filters detected speech segments for decoding. When `whisper_vad_filter` finds **zero** segments it returns success with `has_vad_segments = false` and `whisper_full_with_state` still decodes the original audio. In the smoke test a 2 s near-silent recording with built-in VAD produced a multilingual hallucination in 51.7 s on CPU. Running the standalone `WhisperVadContext::segments_from_samples` first and rejecting 0-segment recordings returned empty output in 56 ms (6 ms on Vulkan); `jfk.wav` with the same gate found 4 speech segments and transcribed correctly. The app must use the standalone VAD gate before `full()`; keep `enable_vad(true)` only as a second filter for speech recordings. [V] ([whisper.cpp](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/whisper.cpp/src/whisper.cpp), [phase0a-smoke.md](phase0a-smoke.md))

Segment metadata is available in whisper-rs: `WhisperSegment::no_speech_probability()`, `n_tokens()`, `get_token(i)` → `WhisperToken::{token_probability, token_data, token_id}`. Use these to reject low-confidence segments instead of relying only on a phrase list. [V] ([segment.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_state/segment.rs), [token.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_state/token.rs))

### 4.4 Evaluation methodology upgrades

- **Sample size:** 30–50 utterances gives coarse WER (a single word changes WER by ~2–3 points at N=40). Aim for ≥100 utterances, or keep 50 and report bootstrap 95% confidence intervals and per-category counts. [E]
- **Split:** dev set for choosing settings, held-out test set touched once; never tune on the test set. [E]
- **Categories:** short commands, long sentences, English-heavy, Hindi-heavy, numbers/times, names, technical jargon, background noise, silence/near-silence, and **silence/noise with the initial prompt active** (prompt leakage). [E]
- **Metrics:** raw and normalised WER/CER; define normalisation explicitly (casefold, strip punctuation, collapse whitespace, map Devanagari digits, map `।` → `.`). Whisper's `EnglishTextNormalizer` is English-specific (number/contraction expansion) and `BasicTextNormalizer` strips diacritics/marks — do not blindly reuse the English one for Hinglish; write a small Hinglish normaliser and test it. [V for normalisers: [basic.py](https://github.com/openai/whisper/blob/main/whisper/normalizers/basic.py), [english.py](https://github.com/openai/whisper/blob/main/whisper/normalizers/english.py)]
- **Report per run:** WER/CER (raw + normalised), p50/p95 latency, real-time factor, peak RSS/VRAM, model load time, silence hallucination rate, prompt-leak rate, script mix of raw output (% Devanagari vs Latin). [E]
- **Reproducibility:** record model file SHA-256, whisper.cpp version, thread count, GPU/CPU, and decoding parameters in the report. [E]

### 4.5 Converter notes

- Dakshina provides a native-script ↔ Latin romanisation lexicon for 12 South Asian languages (CC BY-SA 4.0) — useful as a seed/validation source if you accept share-alike obligations. [V] ([Dakshina](https://github.com/google-research-datasets/dakshina))
- The dictionary + rules design is appropriate; the main risks are spelling-convention drift and Unicode normalisation, not the algorithm. Encode the convention in golden tests (§1.4). [E]

---

## 5. Verified API reference (plan "verify" items resolved)

| Plan assumption | Verified reality (2026-12-25) | Source |
|---|---|---|
| `whisper-rs` GPU features "verify names" | Features: `coreml`, `cuda`, `hipblas`, `intel-sycl`, `metal`, `openblas`, `openmp`, `vulkan`, `raw-api`, `log_backend`, `tracing_backend`. No `accelerate` feature. `vulkan` requires `VULKAN_SDK` at build time and links `vulkan-1`/`vulkan`. | [Cargo.toml](https://docs.rs/crate/whisper-rs/0.16.0/source/Cargo.toml), [build.rs](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/build.rs) |
| `SamplingStrategy` variant fields | `Greedy { best_of: c_int }`, `BeamSearch { beam_size: c_int, patience: c_float }` (patience unused). | [whisper_params.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_params.rs) |
| `FullParams` setters | `set_language`, `set_initial_prompt`, `set_no_context`, `set_suppress_blank`, `set_suppress_nst`, `set_no_timestamps`, `set_single_segment`, `set_n_threads`, `set_n_max_text_ctx`, `set_audio_ctx`, `set_temperature`, `set_temperature_inc`, `set_entropy_thold`, `set_logprob_thold`, `set_no_speech_thold`, `set_print_progress`, `set_print_timestamps`, `set_vad_model_path`, `enable_vad`, `set_vad_params`. | [whisper_params.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_params.rs) |
| Callbacks | `set_segment_callback_safe`, `set_progress_callback_safe`, `set_abort_callback_safe` exist; **abort one is unsound**; raw `set_*_callback` are `unsafe`. | [whisper_params.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_params.rs) |
| Output access | `state.full_n_segments()`, `state.get_segment(i)` / `state.as_iter()`, `segment.to_str_lossy()`, `segment.no_speech_probability()`, `segment.get_token(i)`. | [whisper_state/mod.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_state/mod.rs), [segment.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_state/segment.rs) |
| VAD "verify availability" | Available: `WhisperVadContext::new`, `segments_from_samples`, `detect_speech`, `probabilities`; `WhisperVadParams` defaults 0.5 / 250 ms / 100 ms / 30 ms / 0.1 s. | [whisper_vad.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_vad.rs) |
| `cpal` capture | `build_input_stream(config, data_cb, error_cb, timeout)`; `Stream: Send + Sync`; `play()` required; `pause()` may be unsupported; `ErrorKind` includes `DeviceChanged`, `DeviceNotAvailable`, `DeviceBusy`, `PermissionDenied`, `StreamInvalidated`, `HostUnavailable`. | [traits.rs](https://docs.rs/crate/cpal/0.18.2/source/src/traits.rs), [error.rs](https://docs.rs/crate/cpal/0.18.2/source/src/error.rs) |
| `rubato` resampling | 5.x uses `Fft`/`FixedSync`/`Resampler` + `audioadapter`; `process_all` for clips, `process_into_buffer` for real-time. | [lib.rs](https://docs.rs/crate/rubato/5.1.1/source/src/lib.rs) |
| `enigo` text method | `Enigo::new(&Settings::default())`, `Keyboard::text(&mut self, text: &str)`, `Keyboard::key(Key, Direction)`. Windows maps `\n`→Return, `\t`→Tab. Wayland/libei experimental behind features. | [lib.rs](https://docs.rs/crate/enigo/0.6.1/source/src/lib.rs), [win_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/win/win_impl.rs) |
| Global shortcut `Released` | Delivered on Windows (10 ms `GetAsyncKeyState` polling), macOS (Carbon released event), X11 (`KeyRelease` with detectable auto-repeat). Handler runs on the emitting thread. | [global-hotkey](https://github.com/tauri-apps/global-hotkey/blob/ca9f89a0d9cd19dd3fb1d2a35ee110d6b60c3dae/src/platform_impl/windows/mod.rs) |
| Non-focusable pill window fields | `focus`, `focusable`, `visible`, `alwaysOnTop`, `skipTaskbar`, `decorations`, `transparent`, `shadow`, `resizable`, `acceptFirstMouse`, `visibleOnAllWorkspaces` (unsupported Windows). `macOSPrivateApi` no-op since 2.12.1. | [config.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-utils/src/config.rs) |
| Single instance | Register first; callback gets `argv`/`cwd`. | [README](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/single-instance/README.md) |
| Tray | `tauri` feature `tray-icon`; Linux `libappindicator`; click events unsupported on Linux. | [Cargo.toml](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/Cargo.toml), [docs](https://v2.tauri.app/learn/system-tray/) |
| Capabilities per window | Plugin permissions are per-window; app commands need `AppManifest::commands` to be restricted. `global-shortcut`/`clipboard-manager` default permissions empty; `store` default allows all. | [docs](https://v2.tauri.app/security/capabilities/), [webview/mod.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/src/webview/mod.rs) |
| CSP | Tauri injects nonces/hashes into `script-src`/`style-src`; set `connect-src ipc: http://ipc.localhost`; `freezePrototype` default false; `pattern: isolation` available. | [docs](https://v2.tauri.app/security/csp/), [config.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-utils/src/config.rs) |
| macOS Info.plist | `src-tauri/Info.plist` or `bundle.macOS.infoPlist`; add `NSMicrophoneUsageDescription`, `LSUIElement`. | [context.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-build/src/codegen/context.rs) |
| Updater | `pubkey` required; `requireSignedVersion` default false (downgrade attack documented); dangerous flags exist. | [config.rs](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/updater/src/config.rs) |

---

## 6. Open questions / unverified items

1. **Runtime GPU fallback**: whether a binary built with `whisper-rs` `vulkan` starts and falls back to CPU on a machine without a Vulkan loader/GPU (the build links `vulkan-1`/`vulkan`). Test on a VM/RDP session. [U]
2. **Conversion of Oriserve checkpoints to GGML**: `convert-h5-to-ggml.py` exists, but whether Apex/Prime/Swift convert cleanly and how accuracy survives quantisation is untested. [U]
3. **Actual peak RSS/VRAM** for quantised models on the target 4 GB VRAM laptop and CPU-only laptop — measure in Phase 0; the numbers in §3.1 are estimates. [U]
4. **`Ctrl+Alt+Space` conflicts** on real Windows layouts (AltGr) and common apps — test and keep rebindable. [U]
5. **Wayland compositor support** beyond GNOME 48+/KDE/Hyprland (wlroots, COSMIC, niri) — re-check when Wayland work starts; secondary sources only. [U]
6. **`enigo` on Wayland/libei** — README says experimental with bugs; do not promise it. [U]
7. **Whether `whisper-rs` has fixed the `set_abort_callback_safe` bug / leaks** in a newer release or commit — 0.16.0 is latest on crates.io as of 2026-12-25; check upstream before relying on a fix. [U]
8. **Windows clipboard exclusion formats via `arboard`** — not supported in the plugin path; requires raw Win32 calls. [V that plugin lacks it; U for exact minimal Win32 implementation effort]

---

## 7. Sources

**Crates and upstream source (pinned versions/commits)**
- whisper-rs 0.16.0: [Cargo.toml](https://docs.rs/crate/whisper-rs/0.16.0/source/Cargo.toml), [whisper_params.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_params.rs), [whisper_ctx.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_ctx.rs), [whisper_ctx_wrapper.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_ctx_wrapper.rs), [whisper_state/mod.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_state/mod.rs), [segment.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_state/segment.rs), [token.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_state/token.rs), [whisper_vad.rs](https://docs.rs/crate/whisper-rs/0.16.0/source/src/whisper_vad.rs), [README.md](https://docs.rs/crate/whisper-rs/0.16.0/source/README.md)
- whisper-rs-sys 0.15.0: [build.rs](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/build.rs), [whisper.cpp/src/whisper.cpp](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/whisper.cpp/src/whisper.cpp), [whisper.cpp/CMakeLists.txt](https://docs.rs/crate/whisper-rs-sys/0.15.0/source/whisper.cpp/CMakeLists.txt)
- cpal 0.18.2: [traits.rs](https://docs.rs/crate/cpal/0.18.2/source/src/traits.rs), [error.rs](https://docs.rs/crate/cpal/0.18.2/source/src/error.rs), [sample_format.rs](https://docs.rs/crate/cpal/0.18.2/source/src/sample_format.rs), [lib.rs](https://docs.rs/crate/cpal/0.18.2/source/src/lib.rs)
- rubato 5.1.1: [lib.rs](https://docs.rs/crate/rubato/5.1.1/source/src/lib.rs), [README.md](https://docs.rs/crate/rubato/5.1.1/source/README.md)
- enigo 0.6.1: [lib.rs](https://docs.rs/crate/enigo/0.6.1/source/src/lib.rs), [win_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/win/win_impl.rs), [macos_impl.rs](https://docs.rs/crate/enigo/0.6.1/source/src/macos/macos_impl.rs), [x11rb.rs](https://docs.rs/crate/enigo/0.6.1/source/src/linux/x11rb.rs), [Permissions.md](https://docs.rs/crate/enigo/0.6.1/source/Permissions.md), [README.md](https://docs.rs/crate/enigo/0.6.1/source/README.md)
- zeroize 1.9.2: [lib.rs](https://docs.rs/crate/zeroize/1.9.2/source/src/lib.rs)
- Tauri (commit `e8a7986`, 2026-12-12): [webview/mod.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/src/webview/mod.rs), [tauri-utils/src/config.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-utils/src/config.rs), [tauri/src/manager/mod.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/src/manager/mod.rs), [tauri-build/src/acl.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-build/src/acl.rs), [tauri-build/src/context.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri-build/src/codegen/context.rs), [tauri/Cargo.toml](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/Cargo.toml), [tauri/src/window/mod.rs](https://github.com/tauri-apps/tauri/blob/e8a798648533627cda58889c09ec970a47e56dc8/crates/tauri/src/window/mod.rs)
- tao (commit `42e12a6`, 2026-12-22): [window_state.rs](https://github.com/tauri-apps/tao/blob/42e12a6b8b2aa4e08852be1379e46bd2564677bc/src/platform_impl/windows/window_state.rs), [window.rs](https://github.com/tauri-apps/tao/blob/42e12a6b8b2aa4e08852be1379e46bd2564677bc/src/platform_impl/windows/window.rs)
- global-hotkey 0.11.0 (commit `ca9f89a`, 2026-12-03): [lib.rs](https://github.com/tauri-apps/global-hotkey/blob/ca9f89a0d9cd19dd3fb1d2a35ee110d6b60c3dae/src/lib.rs), [windows/mod.rs](https://github.com/tauri-apps/global-hotkey/blob/ca9f89a0d9cd19dd3fb1d2a35ee110d6b60c3dae/src/platform_impl/windows/mod.rs), [macos/mod.rs](https://github.com/tauri-apps/global-hotkey/blob/ca9f89a0d9cd19dd3fb1d2a35ee110d6b60c3dae/src/platform_impl/macos/mod.rs), [x11/mod.rs](https://github.com/tauri-apps/global-hotkey/blob/ca9f89a0d9cd19dd3fb1d2a35ee110d6b60c3dae/src/platform_impl/x11/mod.rs)
- plugins-workspace (commit `014cb2c`, 2026-12-24): [global-shortcut/src/lib.rs](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/global-shortcut/src/lib.rs), [global-shortcut/permissions/default.toml](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/global-shortcut/permissions/default.toml), [single-instance/README.md](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/single-instance/README.md), [store/permissions/default.toml](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/store/permissions/default.toml), [clipboard-manager/permissions/default.toml](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/clipboard-manager/permissions/default.toml), [clipboard-manager/src/desktop.rs](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/clipboard-manager/src/desktop.rs), [updater/src/config.rs](https://github.com/tauri-apps/plugins-workspace/blob/014cb2ce80d121d8517f71aec1ad446ee1aaa088/plugins/updater/src/config.rs)
- crates.io version checks: [whisper-rs](https://crates.io/crates/whisper-rs), [cpal](https://crates.io/crates/cpal), [enigo](https://crates.io/crates/enigo), [rubato](https://crates.io/crates/rubato), [zeroize](https://crates.io/crates/zeroize), [tauri](https://crates.io/crates/tauri), [tauri-plugin-global-shortcut](https://crates.io/crates/tauri-plugin-global-shortcut), [tauri-plugin-single-instance](https://crates.io/crates/tauri-plugin-single-instance), [tauri-plugin-store](https://crates.io/crates/tauri-plugin-store), [tauri-plugin-clipboard-manager](https://crates.io/crates/tauri-plugin-clipboard-manager), [tauri-plugin-updater](https://crates.io/crates/tauri-plugin-updater), [global-hotkey](https://crates.io/crates/global-hotkey)

**Tauri documentation**
- [Capabilities](https://v2.tauri.app/security/capabilities/) · [CSP](https://v2.tauri.app/security/csp/) · [System Tray](https://v2.tauri.app/learn/system-tray/)

**whisper.cpp / Whisper**
- [whisper.cpp README](https://github.com/ggml-org/whisper.cpp/blob/master/README.md) (memory table, quantization, VAD, Vulkan)
- [whisper.cpp models README](https://github.com/ggml-org/whisper.cpp/blob/master/models/README.md) (SHA-1 table, fine-tune conversion)
- [whisper.cpp CLI README](https://github.com/ggml-org/whisper.cpp/blob/master/examples/cli/README.md) (flags, hallucination guidance)
- [whisper.cpp v1.9.6 release](https://github.com/ggml-org/whisper.cpp/releases/tag/v1.9.6)
- [OpenAI Whisper README](https://github.com/openai/whisper/blob/main/README.md) · [model card](https://github.com/openai/whisper/blob/main/model-card.md) · [paper (arXiv:2212.04356)](https://arxiv.org/abs/2212.04356) · [normalizers](https://github.com/openai/whisper/tree/main/whisper/normalizers)
- Hugging Face: [ggerganov/whisper.cpp tree API](https://huggingface.co/api/models/ggerganov/whisper.cpp/tree/main), [openai/whisper-large-v3-turbo](https://huggingface.co/openai/whisper-large-v3-turbo), [ggml-org/whisper-vad tree API](https://huggingface.co/api/models/ggml-org/whisper-vad/tree/main)

**Hinglish / Indic models and data**
- [Oriserve/Whisper-Hindi2Hinglish-Apex](https://huggingface.co/Oriserve/Whisper-Hindi2Hinglish-Apex) · [Prime](https://huggingface.co/Oriserve/Whisper-Hindi2Hinglish-Prime) · [Swift](https://huggingface.co/Oriserve/Whisper-Hindi2Hinglish-Swift) · [GitHub README](https://github.com/OriserveAI/Whisper-Hindi2Hinglish/blob/main/README.md)
- [shunyalabs/zero-stt-hinglish](https://huggingface.co/shunyalabs/zero-stt-hinglish)
- [AI4Bharat Vistaar](https://github.com/AI4Bharat/Vistaar) · [Dakshina](https://github.com/google-research-datasets/dakshina)

**Security and platform**
- Microsoft Learn: [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput) · [Clipboard Formats](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats) · [GetClipboardSequenceNumber](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getclipboardsequencenumber) · [GetWindowThreadProcessId](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowthreadprocessid) · [GetTokenInformation](https://learn.microsoft.com/en-us/windows/win32/api/securitybaseapi/nf-securitybaseapi-gettokeninformation) · [TOKEN_INFORMATION_CLASS](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ne-winnt-token_information_class)
- [Trojan Source (CVE-2021-42574)](https://trojansource.codes/)
- [wtype README](https://github.com/atx/wtype/blob/master/README.md) · [ydotool README](https://github.com/ReimuNotMoe/ydotool/blob/master/README.md)
- [xdg-desktop-portal GlobalShortcuts](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html) · [This Week in GNOME #189 (Global Shortcuts portal)](https://thisweek.gnome.org/posts/2025/02/twig-189/)
- NVD: [CVE-2025-14569](https://nvd.nist.gov/vuln/detail/CVE-2025-14569), [CVE-2026-10298](https://nvd.nist.gov/vuln/detail/CVE-2026-10298), [CVE-2026-17512](https://nvd.nist.gov/vuln/detail/CVE-2026-17512), [CVE-2026-17513](https://nvd.nist.gov/vuln/detail/CVE-2026-17513), [CVE-2026-110810](https://nvd.nist.gov/vuln/detail/CVE-2026-110810), [CVE-2026-150756](https://nvd.nist.gov/vuln/detail/CVE-2026-150756)
