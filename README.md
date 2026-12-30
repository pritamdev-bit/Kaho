# Kaho (कaho) — Hinglish Voice Typing

Kaho is a local, offline-first Hinglish (Hindi + English) voice typing app for Windows and
Linux desktops: hold a global push-to-talk key, speak, release, and get casual Roman-script
text at the active cursor. Built with Tauri v2 + Rust and local Whisper inference.

The name **कaho** mixes Devanagari `क` with Latin `aho` — the same Hinglish approach the app
uses for your dictation.

## Status

- **Phase 0a — accuracy lab: done.** 41 self-recorded phrases, 8 configs, decision gate recorded
  in `plan.md` §5.3. Default model is the Hinglish fine-tune `apex-hinglish-q8_0`
  (Roman output directly, 27.5% WER / 18.2% CER, p50 ~0.41 s on the RTX 2050, ~941 MB RSS,
  0/3 silence hallucinations); `large-v3-turbo-q8_0` + converter (31.4% WER / 19.7% CER)
  remains available as a fallback.
- **Phase 1 — Roman converter: done.** Three-layer converter (`crates/core/src/transliterate/`)
  with seed dictionaries and tests.
- **Phase 2 — headless core: done.** Audio capture (`Recorder`), Silero VAD gate, whisper-rs
  engine wrapper, verified model downloader, sanitiser, state machine, undo history, word bank,
  and the `hinglish-bench pipeline` command (record → VAD → STT → convert → sanitise → print).
- **Phase 3/4/5 — working desktop app.** Kaho metallic UI + TR icon, settings window,
  non-focusable click-through pill with metallic wave, tray (Settings / Quit), single-instance,
  single-key push-to-talk (`Right Ctrl` default) + combo fallback, rebindable undo/cancel
  shortcuts, AppManifest ACL + per-window capabilities, strict CSP, worker thread, direct
  typing via enigo with blocklist / UIPI pre-check / modifier wait, per-app injection overrides,
  Notepad `WM_CHAR` path, hardened clipboard fallback, model manager, word bank, microphone
  picker, VAD threshold, output options (Roman/Devanagari, capitalisation, punctuation), warm
  microphone, settings persistence, scratchpad.
- **Phase 6 — hardening/packaging: done on Windows; Linux packaging via CI.** Optional PTT
  toggle mode, cancel-chord lifecycle (registered only while recording/transcribing), full
  quit-path cleanup, NSIS + MSI installer bundles (**unsigned**), 100-dictation leak protocol
  (PASS), `cargo audit` review and cross-platform `#[cfg]` review are recorded in
  [`research/phase6-results.md`](research/phase6-results.md). GitHub Actions workflows
  (`.github/workflows/ci.yml`, `release.yml`) run fmt/clippy/tests/audit on Ubuntu 24.04 +
  Windows Server 2022 and build Windows NSIS/MSI plus Linux AppImage, `.deb`, `.rpm` and Arch
  `.pkg.tar.zst` packages on `v*` tags. Still open: held-out accuracy set, code-signing
  certificate, fresh-VM install test, and a real Linux X11 GUI smoke test.

## What works today

- **Kaho UI** — 3D metallic theme using `#000000` background, `#1B1B1B` panels and `#E1E1E1`
  silver text/accents. Settings uses a left sidebar (Dictation, Models, Audio & speech, Typing
  & apps, Word bank, Privacy & data) with one focused panel at a time and Save Settings pinned
  to the sidebar. The pill has a transparent rounded window, a metallic status dot and an
  animated metallic wave visualizer.
- **Getting Started wizard** — on first launch (or Settings → **Run setup guide again**) Kaho
  opens a three-step wizard instead of the settings page:
  1. **Welcome** explains local Hinglish dictation.
  2. **System & model** checks the CPU, RAM, GPU and Vulkan support, recommends a model
     (`apex-hinglish-q8_0` for Vulkan GPUs, `medium-q8_0` for CPU-only with 8 GB+ RAM,
     `small-q8_0` for low-memory systems), and automatically downloads the recommended model
     with live progress (SHA-256 verified). Already-installed models are reused; a
     **Use a different model** picker allows choosing another model (explicit download). If the
     download fails, Retry / Skip for now are offered so setup is never a hard block.
  3. **How to use** shows the active push-to-talk key, how to dictate in any app, undo/cancel
     shortcuts, toggle mode and privacy. **Finish setup** saves the model and opens Settings;
     later launches go straight to Settings. (The first run can finish/skip without a model;
     downloading it later from Settings → Models loads it automatically.)
- **App icon** — the TR monogram, processed to a transparent rounded square and generated for
  Windows `.ico`, macOS `.icns`, PNGs, Store/Square logos and Android/iOS.
- **Push-to-talk** - hold **Right Ctrl** (default on Windows and X11), or choose Right Alt,
  F8, F9, F10, End, Pause or Ctrl+Alt+Space in Settings. Single keys are polled with
  `GetAsyncKeyState` on Windows and X11 `QueryKeymap` on Linux X11 — `RegisterHotKey`/X11
  grabs cannot register a modifier alone without consuming it — and are not consumed. On
  **Wayland** modifier-only keys are not available; Kaho uses a single non-modifier key
  (**F9** default, or F8/F10/End/Pause) through the desktop's GlobalShortcuts portal, or the
  `hinglish-voice-agent dictation toggle` CLI command bound in your desktop settings.
  **Activation → Toggle** makes PTT press-once-to-start / press-again-to-stop for the whole
  session (hold remains the default). In toggle mode the pill shows **Listening.** until the
  second press.
- **Cancel chord** - **Ctrl+Alt+Esc** (rebindable) cancels recording or a queued
  transcription, either while the key is held or during toggle mode. It is registered with
  the OS only while a session is recording/transcribing and unregistered on every exit path
  (normal finish, cancel, error, quit); it is not reserved while idle.
- **Local Whisper** — default `apex-hinglish-q8_0` (Oriserve Whisper-Hindi2Hinglish-Apex, Roman
  Hinglish output, correct English spellings); `large-v3-turbo-q8_0` + converter is selectable.
- **Silence handling** — the small Silero VAD model (~885 KB) is downloaded automatically on
  first use (SHA-256 verified), so silence is rejected before Whisper runs. Even without VAD,
  a near-silence RMS gate, Whisper's `no_speech_prob`/token-confidence filter and a
  repeated-token/known-artifact guard reject hallucinations such as "nan" or "ja ja ja".
- **Warm microphone** — the input stream is opened ahead of time and kept warm for up to
  2 minutes after the app starts or the last dictation, so Bluetooth headsets do not lose the
  first word(s) to startup latency. Audio is discarded while idle. If a fresh stream is needed,
  the pill shows **Starting mic…** until audio flows, then **Listening…**.
- **Word bank** — Settings → Word Bank fixes recurring misspellings. One pair per line:
  `wrong = correct` (or `wrong -> correct`). Phrases work too (`do tin = 2-3`); leave the right
  side empty to delete a word. Matching is whole-word and case-insensitive, applied to the final
  Roman text; the longest phrase wins at each position and replacements do not chain.
- **Models page** — Settings → **Models** lists every Whisper model right in the main panel:
  size, licence, short SHA-256, hardware recommendation, installed/active badge, and
  Download / Re-download / Delete with live progress. A recommendation banner for this PC has
  a one-click **Download recommended** button; the active model dropdown only offers installed
  models. The active model cannot be deleted until you switch to another model and save. Every
  download is SHA-256 verified before use, and downloading the currently saved model makes the
  worker load it automatically.
- **Undo last dictation** — **Ctrl+Alt+Z** (rebindable) sends Backspaces to remove the last
  injected text, only if the same window is still foreground and the dictation is less than
  60 s old. History is cleared on focus change and on quit. **Clear Last Dictation** in
  Settings clears the in-memory undo buffer immediately.
- **Output options** — Output: Roman Hinglish (default) or Devanagari (keeps the model's raw
  script; use `large-v3-turbo-q8_0` for Devanagari). Capitalize and Punctuation toggles apply
  to the final text. With Punctuation on, a trailing full stop is dropped for short fragments
  (1–3 words, e.g. `Haan.` → `Haan`, `Theek hai.` → `Theek hai`) and single incomplete
  sentences with no finite verb/copula (e.g. `Kal morning 10 baje meeting.` → `Kal morning 10
  baje meeting`); complete sentences (`Kal morning das baje meeting hai.`), multi-sentence
  dictations, and `?`/`!` keep their punctuation. Punctuation off still strips all
  `. , ! ? ; :`.
- **Microphone picker & VAD threshold** — choose an input device under Settings → Audio &
  speech; the choice applies immediately (no Save Settings needed), is stored as the stable
  cpal device id so duplicate/similar device names cannot collide, and the worker closes its
  warm stream and reopens the selected device. Legacy name-based settings migrate on load.
  If the selected device is unplugged, Kaho falls back to the system default and logs the
  actual opened device. The Silero VAD speech threshold (0.1–0.9, default 0.5) is on the same
  page.
- **Per-app injection overrides** — one per line in Settings, e.g. `winword.exe = paste`;
  matching is case-insensitive on the foreground executable and overrides the global mode.
- **Clipboard paste fallback** — Injection → Mode → Clipboard paste uses raw Win32 clipboard
  calls: sets `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory=0`
  and `CanUploadToCloudClipboard=0`, restores the previous text only if the clipboard sequence
  number is unchanged, and refuses to overwrite non-text clipboard data (images, files). Paste
  delay is configurable (default 250 ms).
- **Notepad fix** — Windows 11 Notepad (WinUI / `RichEditD2DPT`) corrupts rapid `SendInput`
  Unicode events (characters repeat and turn into `?`). When the foreground app is
  `Notepad.exe`, Kaho sends `WM_CHAR` directly to the focused editor instead. Other apps
  (Word, OpenCode, terminals, browsers) keep using `SendInput`.
- **Privacy & security** — 100% local inference; the only network request is the one-time,
  SHA-256-verified model download. Audio and transcripts stay in memory; history is opt-in and
  off by default; the scratchpad is memory-only. The sanitiser strips control/bidi/zero-width
  characters; injection checks the foreground blocklist, UIPI integrity level, own-window
  refusal and modifier release; the webview has a strict CSP and per-window command ACL.
- **Scratchpad** — Settings shows Raw / Roman / Final text for the last dictation (memory only,
  cleared when the window hides or closes).

## Documents

- [`plan.md`](plan.md) — the revised project plan (Revision 2, 2026-12-25; decision gate recorded 2026-12-26).
- [`research/plan-review.md`](research/plan-review.md) — primary-source research behind the plan: security, memory management, accuracy and verified API facts.
- [`research/phase0a-smoke.md`](research/phase0a-smoke.md) — first smoke-test measurements on this machine.
- [`research/phase0a-results.md`](research/phase0a-results.md) — final Phase 0a matrix, converter evaluation and decision.
- [`research/phase6-results.md`](research/phase6-results.md) — Phase 6 hardening evidence: cancel/quit lifecycle tests, installer build (unsigned), `cargo audit` findings, 100-dictation leak protocol, performance numbers, and remaining gaps.
- [`crates/bench/README.md`](crates/bench/README.md) — how to download models, record phrases and run the Phase 0a matrix.

## Layout

```text
crates/core/    Tauri-free core: audio, models, stt, transliterate, sanitize, state, history,
                wordbank, script
crates/bench/   Phase 0a CLI + headless pipeline (hinglish-bench)
src-tauri/      Tauri v2 shell: tray, shortcuts, hotkey, worker, injector, foreground, system
                probe, debug, commands, capabilities, icons
src/            Settings + Getting Started wizard + pill frontend (Vite + TypeScript)
public/         Static UI assets (icon-128.png)
scripts/        build-vulkan.ps1 (bench), build-app.ps1 (app), build-installer.ps1 (bundles),
                e2e-*.ps1 (automated tests), leak-test.ps1 (100-dictation leak protocol)
.github/workflows/  ci.yml (fmt, frontend, clippy/tests on Ubuntu + Windows, cargo audit),
                    release.yml (Windows NSIS/MSI, Linux AppImage/deb/rpm, Arch package, release)
.cargo/audit.toml   cargo-audit accepted-advisory config (Linux-only zbus advisories)
models/         Downloaded GGML models (git-ignored)
research/       Research notes and evidence
plan.md         Project plan
```

## Requirements

- Windows 10/11 x64 or Linux x86_64 (Linux packages built on Ubuntu 24.04 need glibc 2.39+).
- CPU with AVX2/FMA/F16C (Intel Haswell 2013+ / AMD Zen+). The vulkan releases pin whisper.cpp
  to the portable AVX2 baseline and disable AVX-512/native tuning, so the same binary works on
  any AVX2 CPU; a Vulkan-capable GPU is recommended, CPU inference works without one.
- ~1 GB free disk for the default model, plus ~885 KB for the Silero VAD model.

## Run the app

```powershell
npm install
npm run build           # builds dist/ (settings + pill pages)
.\scripts\build-app.ps1 # builds src-tauri with Vulkan + custom-protocol (production, embedded dist/)
.\target\release\hinglish-voice-agent.exe
```

- First launch opens the **Getting Started** wizard; after finishing (or skipping) the
  Settings window opens. Closing the window hides it to the tray (tray menu: Settings / Quit).
  `onboarding_completed` is persisted in `settings.json`; older settings files see the wizard
  once after upgrading.
- Hold **Right Ctrl** (default), speak Hinglish, release. The pill shows Listening →
  Transcribing → Typing, then the Roman text is typed into the focused window.
- **Ctrl+Alt+Esc** cancels a recording/transcription (the chord is only registered while a
  session is active).
- **Ctrl+Alt+Z** undoes the last dictation (same window, within 60 s).
- Tray → **Quit** (or `quit_app`) runs the full quit path: blocks new sessions, clears the
  undo history, unregisters every global shortcut, signals the worker to drop the warm
  microphone capture stream and Whisper engine, joins it (bounded), then exits.
- Models are read from `$HINGLISH_MODELS_DIR`, `<app_data_dir>/models`, or (development)
  `./models` / `../models`.
- Settings are stored in `<app_data_dir>/settings.json` (validated, written atomically).
- Language options: `hi` (Hindi + English, recommended), `auto` (slower, best for pure
  English), `en`.

### Settings reference

| Setting | Default | Notes |
| --- | --- | --- |
| Push-to-talk key | `RightCtrl` | Right Ctrl / Right Alt / F8 / F9 / Ctrl+Alt+Space |
| Activation | `hold` | `hold` (push-to-talk) or `toggle` (press to start / stop) |
| Undo shortcut | `Ctrl+Alt+Z` | Ctrl+Alt+Z / Ctrl+Shift+Z / Ctrl+Alt+U |
| Cancel shortcut | `Ctrl+Alt+Esc` | Ctrl+Alt+Esc / Ctrl+Alt+X / Ctrl+Alt+C |
| Model | `apex-hinglish-q8_0` | Manage Models for download/delete |
| Language | `hi` | `hi`, `auto`, `en` |
| Output | `roman` | `roman` or `devanagari` (raw model script) |
| Max recording length | `60` s | 5–120 s |
| Microphone | System default | Falls back to default if the device is missing |
| VAD threshold | `0.5` | 0.1–0.9; higher = stricter |
| Voice activity detection | on | Rejects silence |
| Capitalize / Punctuation | on / on | Applied to final text; smart trailing full stop (dropped for 1–3 word fragments and incomplete single sentences, kept for complete/multi-sentence text) |
| Injection mode | `type` | `type` or `paste` |
| Paste delay | `250` ms | 50–2000 ms; wait before restoring clipboard |
| Per-app overrides | empty | `app.exe = paste` or `app.exe = type`, one per line |
| Blocked apps | keepass, 1password, bitwarden | Case-insensitive substring match |
| Last dictation | memory-only | Undo buffer; cleared on focus change/hide/quit |
| Word bank | empty | `wrong = correct` pairs, up to 500 entries |
| Onboarding | pending | Set by the Getting Started wizard; **Run setup guide again** replays it |

### Word bank example

```text
vaise = waise
yah ek = AI ka
kaaphi = kaafi
pahle = pehle
sirph = sirf
aaega = aayega
nahin = nahi
do tin year = 2-3 years
vaali = wali
zyaada = zyada
vah = woh
donon = dono
specially = especially
english bol raha hoon = Hinglish mein bol raha hoon
jo message = jo bhi message
hindi = Hindi
```

## Automated tests

```powershell
# Unit/integration tests: core (74), bench (8), src-tauri (13) = 95 tests
cargo test --release --workspace

# Full GUI path without speaking: launches a WinForms text box, starts the app with
# HINGLISH_TEST_WAV, simulates holding the PTT key (Right Ctrl by default), verifies the text.
.\scripts\e2e-test.ps1

# Same test with the three-key combo binding (Ctrl+Alt+Space).
.\scripts\e2e-test.ps1 -Combo

# Toggle activation mode (tap PTT to start, tap again to stop).
.\scripts\e2e-test.ps1 -Toggle -Expected "Kal morning das baje meeting hai."
.\scripts\e2e-test.ps1 -Toggle -Combo -Expected "Kal morning das baje meeting hai."

# Cancel chord lifecycle (Ctrl+Alt+Esc while recording): nothing typed, chord unregistered.
.\scripts\e2e-test.ps1 -Cancel

# Quit path while recording: invokes quit_app via CDP, expects clean exit + cleanup log lines.
.\scripts\e2e-quit.ps1

# Word bank applied to the final text (das -> 10).
.\scripts\e2e-test.ps1 -WordBank "das=10" -Expected "Kal morning 10 baje meeting hai."

# Clipboard paste fallback (uses a throwaway settings file with injection_mode=paste).
.\scripts\e2e-test.ps1 -Paste

# Undo last dictation (same-window undo + refusal in a different window).
.\scripts\e2e-undo.ps1

# Rebound undo chord + custom settings via a throwaway settings JSON.
.\scripts\e2e-undo.ps1 -UndoChord "Ctrl+Shift+Z" -SettingsJson '{"undo_hotkey":"Ctrl+Shift+Z"}'
.\scripts\e2e-test.ps1 -SettingsJson '{"punctuation":false}' -Expected "Kal morning das baje meeting hai"
.\scripts\e2e-test.ps1 -SettingsJson '{"app_overrides":[{"exe":"pwsh.exe","mode":"paste"}]}'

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

# Leak protocol: warm-up + 100 dictations (normal, cancel, max-length), memory every 10 rounds.
.\scripts\leak-test.ps1 -CsvOut "$env:TEMP\hinglish-leak.csv"
```

`e2e-notepad.ps1` opens a unique temp file in Notepad, reads the editor through UI Automation,
and closes only that tab (Notepad restores the user's previous tabs, so it never kills
Notepad). `e2e-undo.ps1` uses two WinForms targets to verify same-window undo and wrong-window
refusal.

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
- **Windows installer:** `.\scripts\build-installer.ps1` runs the Tauri bundler with the same
  MSVC/Ninja/libclang/Vulkan environment and `--features vulkan,custom-protocol`, producing
  NSIS (`.exe`) and MSI bundles in `D:\t\release\bundle` (copied to `target\release\bundle`).
  The installer is **unsigned** — no Authenticode certificate was available; see
  [`research/phase6-results.md`](research/phase6-results.md) for how to sign it later.
- Note: `Cargo.toml` patches `whisper-rs-sys` to `vendor/whisper-rs-sys` to fix a Vulkan shader
  generation failure with newer `glslc` (see the comment in `Cargo.toml`).

## Build on Linux

CI builds Linux packages on Ubuntu 24.04 (glibc 2.39+). The same steps work locally:

```bash
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  build-essential cmake ninja-build pkg-config libclang-dev \
  libgtk-3-dev libgtk-3-bin libwebkit2gtk-4.1-dev libayatana-appindicator3-dev \
  librsvg2-dev libasound2-dev libvulkan-dev glslc patchelf libx11-dev
export LIBCLANG_PATH="$(dirname "$(find /usr/lib/llvm-* -maxdepth 2 -name libclang.so | sort -V | tail -n1)")"
npm ci
npm run tauri -- build --features vulkan,custom-protocol --bundles appimage,deb,rpm,pacman
```

Outputs land in `target/release/bundle/{appimage,deb,rpm,pacman}`:
`Kaho_<ver>_amd64.AppImage`, `Kaho_<ver>_amd64.deb`, `Kaho-<ver>-1.x86_64.rpm`, and the
pacman source set (`Kaho_<ver>_x86_64.tar.gz`, `PKGBUILD`, `.SRCINFO`). Tauri's pacman target
does not create a `.pkg.tar.zst` itself; build it with `makepkg` on Arch (or in the
`archlinux:base-devel` container used by CI):

```bash
cd target/release/bundle/pacman
makepkg --nodeps --noconfirm   # -> kaho-bin-<ver>-1-x86_64.pkg.tar.zst
```

Runtime dependencies are declared in `src-tauri/tauri.conf.json` (`bundle.linux.*`):

- `.deb`: `libwebkit2gtk-4.1-0`, `libgtk-3-0t64 | libgtk-3-0`, `libayatana-appindicator3-1`,
  `libasound2t64 | libasound2`, `libvulkan1`, `librsvg2-2`, `wl-clipboard` (recommends `wtype`)
- `.rpm`: `webkit2gtk4.1`, `gtk3`, `libappindicator-gtk3`, `alsa-lib`, `vulkan-loader`,
  `librsvg2`, `wl-clipboard` (recommends `wtype`)
- pacman: `webkit2gtk-4.1`, `gtk3`, `libayatana-appindicator`, `alsa-lib`,
  `vulkan-icd-loader`, `librsvg`, `wl-clipboard` (optdepends `wtype`; plus a Vulkan ICD such as
  `vulkan-intel`, `vulkan-radeon`, `vulkan-nouveau` or `nvidia-utils` for GPU inference)

For local Wayland runs, install `wl-clipboard` and `wtype` (`sudo apt install wl-clipboard wtype`).

Linux notes:

- **X11:** single-key PTT works with Right Ctrl (default), Right Alt, F8/F9/F10, End, Pause
  or combos, polled via X11 `QueryKeymap`; typing uses XTEST.
- **Wayland:** modifier-only keys (Right Ctrl/Right Alt) cannot be registered by Wayland
  shortcut systems, so Kaho uses a single non-modifier key — **F9** by default (F8/F10/End/
  Pause also work) — through the desktop's **GlobalShortcuts portal** (KDE Plasma, GNOME 49+,
  niri). On Sway, Hyprland or GNOME 46 (Ubuntu 24.04), bind the CLI command in your desktop
  settings instead:
  - Sway: `bindsym F9 exec hinglish-voice-agent dictation start` and
    `bindsym --release F9 exec hinglish-voice-agent dictation stop` (hold), or
    `bindsym F9 exec hinglish-voice-agent dictation toggle`.
  - Hyprland: `bind = , F9, global, kaho:dictation` (portal) or
    `bind = , F9, exec, hinglish-voice-agent dictation toggle`.
  - GNOME 46 and older: Settings → Keyboard → Custom Shortcuts with
    `hinglish-voice-agent dictation toggle` bound to F9.
  - Other commands: `dictation start`, `dictation stop`, `dictation cancel`.
  - Wayland paste copies the transcript with `wl-clipboard` (`wl-copy`) and sends Ctrl+V via
    `wtype` (wlroots/Hyprland/Sway/niri) or the RemoteDesktop portal (KDE/GNOME; first paste
    asks permission). Install `wl-clipboard` (a package dependency) and `wtype` (recommended).
    The transcript stays on the clipboard after pasting.
- Foreground-window checks (blocklist, elevated-window refusal, per-app overrides and
  same-window undo) are still Windows-only and are skipped on Linux; undo/cancel shortcuts
  are X11/Windows-only (use `dictation cancel` on Wayland).
- The AppImage needs FUSE 2 (`libfuse2t64` on Ubuntu 24.04, `libfuse2` on 22.04) or run it
  with `--appimage-extract-and-run`.
- Packages built on Ubuntu 24.04 require glibc 2.39+ (Ubuntu 24.04+, Fedora 40+, current Arch).
- Linux GUI smoke tests have not been run yet (see Known gaps).

## CI and releases

- `.github/workflows/ci.yml` runs on pushes to `main`, pull requests and manual dispatch:
  `cargo fmt --all -- --check`, frontend `npm ci && npm run build`, `cargo clippy --workspace
  --all-targets --locked -- -D warnings` and `cargo test --locked --workspace` on
  `ubuntu-24.04` + `windows-2022`, and `cargo audit` (cargo-audit 0.23.0). It is also called
  as a reusable workflow by the release pipeline.
- `.github/workflows/release.yml` runs on `v*` tags and manual dispatch. After CI passes it
  builds on `windows-2022` (NSIS `.exe` + MSI, Vulkan SDK 1.4.370.0, VBSCRIPT enabled for
  WiX) and `ubuntu-24.04` (AppImage, `.deb`, `.rpm`, pacman source), then builds the Arch
  package with `makepkg` in an `archlinux:base-devel` container. On `v*` tags it publishes a
  GitHub release with all packages, `PKGBUILD`/`.SRCINFO`, the pacman `.tar.gz` and
  `SHA256SUMS.txt`; the tag must match `src-tauri/tauri.conf.json`'s version. (GitHub renames
  the hidden `.SRCINFO` release asset to `default.SRCINFO`; rename it back for AUR use.)
- All third-party actions are pinned by commit SHA.
- `cargo audit` reads `.cargo/audit.toml`, which accepts only the three unmaintained-crate
  warnings in the Linux-only `zbus` 5.x stack (`zbus`/`zvariant` vulnerabilities are fixed in
  5.19.2 / 5.15.2); any new advisory fails CI.
- Windows installers produced by CI are **unsigned** (no Authenticode certificate), same as
  the local build.

## Known gaps / next steps

Phase 5 and Phase 6 are complete on Windows except for the items below; full evidence and
numbers are in [`research/phase6-results.md`](research/phase6-results.md):

- **Code signing:** the NSIS/MSI installers are unsigned (no Authenticode certificate was
  available), so Windows SmartScreen will warn on first run. Signing steps are in
  `research/phase6-results.md` §4. macOS signing/notarisation also needs an Apple Developer
  certificate on a Mac.
- **Held-out accuracy set:** current accuracy numbers use the 41 self-recorded phrases that
  seeded parts of the converter dictionaries and word bank. A fresh held-out phrase set is
  still needed for an unbiased release number.
- **Other platforms / clean VM:** Linux packages (AppImage, `.deb`, `.rpm`, Arch) are built by
  the release workflow, but a real Linux X11/Wayland GUI smoke test and an Arch install test
  have not been run yet; macOS is deferred. The Windows installer has not been tested on a
  clean VM. Linux X11 supports single-key PTT; Wayland supports single non-modifier keys
  (F8/F9/F10/End/Pause) via the GlobalShortcuts portal or the `dictation` CLI commands, with
  paste via `wl-clipboard` + `wtype`/RemoteDesktop portal. Wayland foreground-window checks,
  undo/cancel shortcuts and clipboard restore remain limited, and foreground checks are
  Windows-only.
- **`cargo audit`:** the 2026-12 zbus/zvariant vulnerabilities are fixed by `zbus 5.19.2` and
  `zvariant 5.15.2` (now locked). Only three unmaintained-crate warnings remain in the
  Linux-only `zbus` 5.x stack pulled by `tauri-plugin-single-instance` 2.5.5; they are not
  compiled on Windows and no fixed upstream plugin release exists yet (2.5.5 and
  3.0.0-alpha.3 still require `zbus ^5.9`). They are accepted and documented in
  `.cargo/audit.toml` (details and mitigation in `research/phase6-results.md` §5 and §15);
  remove the ignores when the plugin moves to `zbus` 6.x.
- **whisper.cpp pin:** vendored 1.8.3 via `whisper-rs-sys` 0.15.0; bump when `whisper-rs`
  updates (tracked in `plan.md` §10).
- **Optional later:** local LLM spelling/punctuation, streaming partial transcription, voice
  commands ("new line", "delete that"), Wayland support, opt-in per-user adaptation, opt-in
  on-disk history.
