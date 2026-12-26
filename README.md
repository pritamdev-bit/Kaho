# Kaho (कaho) — Hinglish Voice Typing

Kaho is a local, offline-first Hinglish (Hindi + English) voice typing app for the desktop:
hold a global push-to-talk key, speak, release, and get casual Roman-script text at the active
cursor. Built with Tauri v2 + Rust and local Whisper inference.

## Status

- **Phase 0a — accuracy lab: done.** 41 self-recorded phrases, 8 configs, decision gate recorded
  in `plan.md` §5.3. Default model is now the Hinglish fine-tune `apex-hinglish-q8_0`
  (Roman output directly, 27.5% WER / 18.2% CER, p50 ~0.41 s on the RTX 2050, ~941 MB RSS,
  0/3 silence hallucinations); `large-v3-turbo-q8_0` + converter (31.4% WER / 19.7% CER)
  remains available as a fallback.
- **Phase 1 — Roman converter: done.** Three-layer converter (`crates/core/src/transliterate/`)
  with seed dictionaries and tests.
- **Phase 2 — headless core: done.** Audio capture (`Recorder`), Silero VAD gate, whisper-rs
  engine wrapper, verified model downloader, sanitiser, state machine, undo history, and the
  `hinglish-bench pipeline` command (record → VAD → STT → convert → sanitise → print).
- **Phase 3 — Tauri shell: first working version.** Settings window, non-focusable pill,
  tray (Settings / Quit), single-instance, push-to-talk (`Right Ctrl` by default, or a combo
  such as `Ctrl+Alt+Space`), cancel (`Ctrl+Alt+Esc`) and undo (`Ctrl+Alt+Z`) shortcuts,
  AppManifest ACL + per-window capabilities, strict CSP, worker thread, direct typing via
  enigo with blocklist / UIPI pre-check / modifier wait, hardened clipboard fallback, model
  manager, word bank, settings persistence, scratchpad.

## Documents

- [`plan.md`](plan.md) — the revised project plan (Revision 2, 2026-12-25; decision gate recorded 2026-12-26).
- [`research/plan-review.md`](research/plan-review.md) — primary-source research behind the plan: security, memory management, accuracy and verified API facts.
- [`research/phase0a-smoke.md`](research/phase0a-smoke.md) — first smoke-test measurements on this machine.
- [`research/phase0a-results.md`](research/phase0a-results.md) — final Phase 0a matrix, converter evaluation and decision.
- [`crates/bench/README.md`](crates/bench/README.md) — how to download models, record phrases and run the Phase 0a matrix.

## Layout

```text
crates/core/    Tauri-free core: audio, models, stt, transliterate, sanitize, state, history, script
crates/bench/   Phase 0a CLI + headless pipeline (hinglish-bench)
src-tauri/      Tauri v2 shell: tray, shortcuts, worker, injector, commands, capabilities
src/            Settings + pill frontend (Vite + TypeScript)
scripts/        build-vulkan.ps1 (bench), build-app.ps1 (Tauri app)
models/         Downloaded GGML models (git-ignored)
research/       Research notes and evidence
plan.md         Project plan
```

## Run the app

```powershell
npm install
npm run build          # builds dist/ (settings + pill pages)
.\scripts\build-app.ps1 # builds src-tauri with Vulkan + custom-protocol (production, embedded dist/) -> target\release\hinglish-voice-agent.exe
.\target\release\hinglish-voice-agent.exe
```

- The settings window opens; closing it hides it to the tray (tray menu: Settings / Quit).
- Hold **Right Ctrl** (default), speak Hinglish, release. The pill shows Listening →
  Transcribing → Typing, then the Roman text is typed into the focused window. In Settings you
  can switch the push-to-talk key to **Right Alt**, **F8**, **F9**, or the three-key combo
  **Ctrl+Alt+Space**.
- Single-key push-to-talk (Right Ctrl / Right Alt / F8 / F9) is watched with a 10 ms
  `GetAsyncKeyState` poll because Windows' `RegisterHotKey` cannot register a modifier key on
  its own. The key is not consumed, so pick one that does not conflict with your apps; Right
  Ctrl is the safest choice.
- **Ctrl+Alt+Esc** cancels a recording/transcription.
- **Ctrl+Alt+Z** undoes the last dictation (sends Backspaces) only if the same window is still
  foreground and the dictation is less than 60 s old.
- **Settings → Manage Models** opens the model manager: download / re-download / delete models
  with live progress, size, licence, short SHA-256 and a hardware recommendation. The active
  model cannot be deleted until you switch to another model and save. Every download is
  SHA-256 verified before use.
- **Clipboard paste fallback** (Injection → Mode → Clipboard paste) uses raw Win32 clipboard
  calls: it sets `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory=0`
  and `CanUploadToCloudClipboard=0`, restores the previous text only if the clipboard sequence
  number is unchanged, and refuses to overwrite non-text clipboard data (images, files). Paste
  delay is configurable (default 250 ms).
- Default model is `apex-hinglish-q8_0` (Oriserve Whisper-Hindi2Hinglish-Apex, Roman Hinglish
  output directly, correct English spellings). `large-v3-turbo-q8_0` + the Devanagari→Roman
  converter is still selectable in Settings.
- The microphone stream is opened ahead of time and kept warm for up to 2 minutes after the
  app starts or the last dictation, so Bluetooth headsets do not lose the first word(s) to
  stream startup latency. Audio is discarded while idle and never leaves the machine. If the
  stream has to be opened fresh, the pill shows **Starting mic...** until audio is flowing,
  then **Listening...**.
- Models are read from `$HINGLISH_MODELS_DIR`, `<app_data_dir>/models`, or (development)
  `./models` / `../models`.
- Settings are stored in `<app_data_dir>/settings.json` (validated, written atomically).
- Language options: `hi` (Hindi + English, recommended), `auto` (slower, best for pure
  English), `en`.
- Windows 11 Notepad (WinUI / `RichEditD2DPT`) corrupts rapid `SendInput` Unicode events
  (characters repeat and turn into `?`). When the foreground app is `Notepad.exe`, the app
  sends `WM_CHAR` directly to the focused editor instead, which is instant and reliable.
  Other apps (Word, OpenCode, terminals, browsers) keep using `SendInput`.
- **Word bank:** Settings → Word bank fixes recurring misspellings. One pair per line:
  `wrong = correct` (or `wrong -> correct`). Phrases work too (`do tin = 2-3`); leave the right
  side empty to delete a word. Matching is whole-word and case-insensitive, applied to the
  final Roman text; the longest phrase wins at each position and replacements do not chain.
  Example lines:
  ```text
  yah ek = AI ka
  kaaphi = kaafi
  Pahle = Pehle
  sirph = sirf
  aaega = aayega
  nahin = nahi
  do tin = 2-3
  vaali = wali
  zyaada = zyada
  vah = woh
  donon = dono
  ```

## Automated tests

```powershell
# Unit/integration tests: core (52), bench (8), src-tauri (2)
cargo test --release --workspace

# Full GUI path without speaking: launches a WinForms text box, starts the app with
# HINGLISH_TEST_WAV, simulates holding the PTT key (Right Ctrl by default), verifies the text.
.\scripts\e2e-test.ps1

# Same test with the three-key combo binding (Ctrl+Alt+Space).
.\scripts\e2e-test.ps1 -Combo

# Word bank applied to the final text (das -> 10).
.\scripts\e2e-test.ps1 -WordBank "das=10" -Expected "Kal morning 10 baje meeting hai."

# Clipboard paste fallback (uses a throwaway settings file with injection_mode=paste).
.\scripts\e2e-test.ps1 -Paste

# Undo last dictation (same-window undo + refusal in a different window).
.\scripts\e2e-undo.ps1

# Silence must type nothing (VAD gate).
.\scripts\e2e-test.ps1 -Wav crates\bench\recordings\silence_01.wav -ExpectEmpty

# Real-microphone path (no test WAV): hold PTT for 3 s of room audio; expects silence.
.\scripts\e2e-test.ps1 -UseMic -ExpectEmpty
.\scripts\e2e-multi.ps1 -UseMic -Rounds 2

# Microsoft Word target, Windows 11 Notepad target, and multi-round same-session tests.
.\scripts\e2e-word.ps1
.\scripts\e2e-notepad.ps1
.\scripts\e2e-notepad.ps1 -Wav crates\bench\recordings\long_01.wav -Expected "Kal subah nau baje se gyaarah baje tak team ke saath sprint planning ki meeting hai aur usmen ham next release ke tasks discuss karenge."
.\scripts\e2e-multi.ps1
```

`e2e-notepad.ps1` opens a unique temp file in Notepad, reads the editor through UI Automation,
and closes only that tab (Notepad restores the user's previous tabs, so it never kills
Notepad).

Test hooks (environment variables, off by default): `HINGLISH_TEST_WAV` makes the worker use a
WAV file instead of the microphone when recording starts; `HINGLISH_TEST_TARGET_EXE` makes
injection refuse unless that executable is foreground (safety for automated tests);
`HINGLISH_TEST_HOTKEY` overrides the PTT binding for a test run without changing saved
settings; `HINGLISH_TEST_WORD_BANK="from=to;from2=to2"` overrides the word bank for a test run;
`HINGLISH_TEST_SETTINGS=<file>` makes the app use a throwaway settings file (E2E scripts use
this so the user's saved word bank/hotkey/model do not affect test results);
`HINGLISH_DEBUG_LOG=<file>` writes lifecycle events (never transcript text or audio);
`HINGLISH_DEBUG_TEXT=1` additionally logs raw/roman/final text for diagnosing conversion or
typing issues.

## CLI quick start

```powershell
# Build the Phase 0a CLI (needs CMake and libclang; see crates/bench/README.md)
cargo build --release -p hinglish-bench

# List / verify pinned models
.\target\release\hinglish-bench.exe models list
.\target\release\hinglish-bench.exe models verify small-q8_0

# Headless end-to-end pipeline: record (or --wav) -> VAD -> STT -> convert -> sanitise
.\target\release\hinglish-bench.exe pipeline --wav crates\bench\recordings\my_test.wav --threads 8 --flash-attn

# Convert Devanagari text to Roman Hinglish
.\target\release\hinglish-bench.exe convert "कल मॉर्निंग 10 बजे मीटिंग है"
```

## Build prerequisites on Windows

- Rust toolchain from `rust-toolchain.toml` (≥ 1.94).
- CMake on `PATH` (`pip install cmake` works).
- `libclang` for bindgen: `pip install libclang`, then set `LIBCLANG_PATH` to the directory
  containing `libclang.dll` (for example
  `%APPDATA%\Python\Python314\site-packages\clang\native`).
- GPU build (Vulkan): install the Vulkan SDK (or use a local SDK layout with
  `Include\vulkan\vulkan.h`, `Lib\vulkan-1.lib`, `Bin\glslc.exe`), then run
  `.\scripts\build-vulkan.ps1` (bench) or `.\scripts\build-app.ps1` (app). The scripts set
  `VULKAN_SDK`, Ninja, vcvars64 and a short target dir; see their headers for why.
  `build-app.ps1` enables Tauri's `custom-protocol` feature so the release exe embeds `dist/`
  and loads the bundled UI instead of `devUrl` (`http://localhost:1420`).
  `--features cuda` / `--features metal` are wired for later GPU builds.
- Note: `Cargo.toml` patches `whisper-rs-sys` to `vendor/whisper-rs-sys` to fix a Vulkan shader
  generation failure with newer `glslc` (see the comment in `Cargo.toml`).
