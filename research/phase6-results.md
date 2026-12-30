# Phase 6 hardening, packaging and verification results

Date: 2026-12-27
Machine: Windows 11 (x64), Rust 1.99.1, Node 24.21.0, npm 11.7.0, cargo-audit 0.23.0
(advisory DB 1695 advisories), RTX 2050 (4 GB VRAM), Vulkan backend, whisper.cpp 1.8.3.
Build: `--features vulkan,custom-protocol`, `CARGO_TARGET_DIR=D:\t`.

This document records the Phase 6 work: optional PTT toggle mode, cancel-chord lifecycle,
quit-path cleanup, installer build and signing status, `cargo audit` findings, the
100-dictation leak protocol, fresh performance numbers, cross-platform guard review, and the
remaining gaps (held-out accuracy set, Linux/macOS smoke tests, clean-VM install).

## 1. PTT toggle mode

- New setting `ptt_mode`: `"hold"` (default; push-to-talk) or `"toggle"` (press once to start,
  press again to stop). Validated in `Settings::validate` (anything else resets to `hold`),
  exposed in Settings → Activation.
- `AppState.ptt_toggle` mirrors the setting; `toggle_active` tracks a toggle session. Both the
  polled single-key path (`RightCtrl`, etc.) and the combo path (`Ctrl+Alt+Space`) go through
  `ptt_pressed` / `ptt_released`; releases are ignored in toggle mode.
- `worker.rs` resets `toggle_active` and `cancel_requested` when a session finishes, errors,
  or is cancelled, so a press that arrives while the worker is transcribing/injecting is
  dropped instead of starting a stale session (matching the plan's "ignore while busy").
- Changing `ptt_mode` takes effect on **Save** without restarting the app.

Evidence (release exe):

- `.\scripts\e2e-test.ps1 -Toggle -Expected "Kal morning das baje meeting hai."` → PASS.
  Log: `ptt single key 0x00a3 Pressed` → `ptt toggle start` → `record_session (test wav)
  start` → `Released` (ignored) → `Pressed` → `ptt toggle stop` → `transcribed` → `inject ok`.
- Hold mode (default) unchanged: `.\scripts\e2e-test.ps1` → PASS.

## 2. Cancel-chord lifecycle

- The cancel chord (default `Ctrl+Alt+Esc`, rebindable) is **no longer registered at startup**.
  `CancelGuard::activate` registers it at the start of `record_session`; `Drop` calls
  `deactivate_cancel`, which unregisters it and clears `active_cancel`.
- It stays registered while recording **and** while the blocking Whisper transcription runs.
  The shortcut handler only sets `cancel_requested` and sends `WorkerCommand::Cancel`;
  `transcribe_and_inject` checks the flag immediately after `engine.transcribe` returns and
  again right before injection, and the worker loop also polls it on its 50 ms tick.
- Before actual injection, `deactivate_cancel` runs (chord released before any typing), and
  a cancel that raced with deactivation is still honoured.
- `save_settings` treats the cancel chord as registered only when `active_cancel` is `Some`;
  its transactional re-registration unregisters the old chord, registers the new one (if a
  session is active), and rolls back on failure. Changing the cancel chord during a session
  updates `active_cancel` so the guard later unregisters the new chord.
- Quit claims `active_cancel` (logging the unregistration exactly once) before
  `unregister_all`, so the registration/unregistration counts stay balanced across quit races.

Evidence:

- `.\scripts\e2e-test.ps1 -Cancel` → PASS. Actual target text empty. Log:
  `cancel chord … registered` → `shortcut … Escape Pressed` → `recording cancelled (test wav)`
  → `cancel chord … unregistered`; counts registered=1, unregistered=1.
- Normal dictation logs show the chord is registered at the start of `record_session` and
  unregistered before `injecting:`; while idle the chord is not registered (so
  `Ctrl+Alt+Esc` remains available to other apps). The guard lives in `record_session` around
  the `transcribe_and_inject` call, so it stays active during blocking transcription and is
  released by `deactivate_cancel` immediately before injection (or by `Drop` on any path).
- 100-round leak protocol balance check: registered == unregistered (see §6).

## 3. Quit-path cleanup

- `AppState.exit_requested` is an `Exiting` guard: shortcut handling, PTT presses/releases,
  worker start, undo, transcription/injection, and model loading all check it; nothing new
  starts and nothing is injected after quit begins.
- `quit(app)` (shared by tray **Quit** and the `quit_app` IPC command) runs once:
  1. sets `exit_requested` atomically;
  2. clears/zeroizes the undo history;
  3. sends `WorkerCommand::Shutdown` and drops the worker channel sender;
  4. spawns a short-lived cleanup thread (`quit-cleanup`) — needed because tray handlers run
     on the main thread, while `tauri-plugin-global-shortcut` dispatches to the main thread and
     blocks on a channel;
  5. cleanup claims/logs any active cancel chord, calls `unregister_all()` for every global
     shortcut, hides the pill, and waits (bounded to 5 s) for the worker thread
     (`JoinHandle` stored in `AppState.worker_handle`) to exit;
  6. the worker breaks out of its loop, drops the warm capture stream, drops the engine
     (state then context), clears history, and logs `worker stopped`;
  7. history is cleared once more, then `app.exit(0)`.
- If a transcription is still running after 5 s, the cleanup logs `worker still busy; exiting`
  and exits anyway; process teardown releases remaining memory.
- Worker command handling now covers `Shutdown` in idle, recording (real mic and test WAV)
  and test-WAV loop paths; `SessionEnd::Exit` drops the active `Recorder` before the engine.

Evidence:

- `.\scripts\e2e-quit.ps1` → PASS (see §9 for log excerpt): starts recording, invokes
  `quit_app` via CDP while the worker is recording, waits for process exit, and asserts
  `quit: requested`, `cancel chord … unregistered`, `worker stopped`, `quit: worker stopped`,
  `quit: exiting`.

## 4. Installer and signing

- Added `scripts/build-installer.ps1`: runs the Tauri CLI bundler (`tauri build --features
  vulkan,custom-protocol`) inside the same MSVC/Ninja/libclang/Vulkan environment as
  `build-app.ps1`, then copies bundles from `D:\t\release\bundle` to
  `target\release\bundle` and refreshes `target\release\hinglish-voice-agent.exe`.
- Bundles built (unsigned), 2026-12-27 19:09 local, Tauri CLI from `node_modules`:
  - NSIS installer: `target\release\bundle\nsis\Kaho_0.1.0_x64-setup.exe` — 8,918,060 bytes
    (8.5 MiB), SHA-256 `9e52d8e83911d04ceba1bdbac10f32aafe5c9c5372a60866b7e2952509b82614`.
  - MSI installer: `target\release\bundle\msi\Kaho_0.1.0_x64_en-US.msi` — 39,366,656 bytes
    (37.5 MiB), SHA-256 `676c0255896b9d2461d4751da96e3c8bc2649780b922553f4f3eb4d4d3efc77b`.
  - App exe refreshed alongside bundles: `target\release\hinglish-voice-agent.exe` (same file
    as `D:\t\release\hinglish-voice-agent.exe`, 19:09 local); all E2E runs in §9 used this exe.
  - Wizard/branding icons come from `src-tauri/icons` (TR icon); the installer name uses the
    product name `Kaho`.
- **Code signing: NOT signed.** No Authenticode certificate/thumbprint or timestamp service
  credentials exist on this machine. Windows SmartScreen will warn on first run; this is the
  documented status allowed by plan §13. To sign later, configure
  `bundle.windows.{ digestAlgorithm: "sha256", certificateThumbprint: "<thumbprint>",
  timestampUrl: "http://timestamp.digicert.com" }` in `src-tauri/tauri.conf.json` (or use a
  Tauri signing command) with a real code-signing certificate, rebuild, and verify with
  `Get-AuthenticodeSignature`.
- `src-tauri/Info.plist` contains `NSMicrophoneUsageDescription` (Kaho microphone explanation)
  and `LSUIElement` (true; tray-only agent, no Dock icon). It is merged into macOS bundles by
  Tauri; no macOS build/sign/notarisation was possible on this Windows machine.
- Fresh-machine install test was not performed (no clean Windows VM available); the installer
  was built and inspected only. Model download flow is covered by the CLI/unit tests and the
  app's Model Manager from earlier phases.

## 5. `cargo audit` (2026-12-27)

`cargo audit` (cargo-audit 0.23.0, 1695 advisories, 529 dependencies scanned in `Cargo.lock`)
reports **1 vulnerability and 3 unmaintained warnings**, all in the Linux-only D-Bus stack
pulled in by `tauri-plugin-single-instance` 2.5.5:

| Crate | Version | Advisory | Severity | Status |
| --- | --- | --- | --- | --- |
| `zbus` | 5.19.0 | RUSTSEC-2026-0724 — message with an unknown header field can cut a program off from D-Bus (2026-12-26) | 5.5 medium | Fixed in ≥ 6.9.0; plugin requires `zbus ^5.9` (Linux target only) |
| `zbus_names` | 4.3.5 | RUSTSEC-2026-0371 — unmaintained (2026-10-16) | warning | No fixed upgrade |
| `zvariant` | 5.15.1 | RUSTSEC-2026-0370 — unmaintained (2026-10-16) | warning | No fixed upgrade |
| `zvariant_derive` | 5.15.1 | RUSTSEC-2026-0372 — unmaintained (2026-10-16) | warning | No fixed upgrade |

Why these are documented rather than patched:

- `cargo tree --target all -i zbus@5.19.0` shows the only path is
  `tauri-plugin-single-instance 2.5.5 → zbus` and the plugin declares `zbus = "5.9"` only under
  `[target.'cfg(target_os = "linux")'.dependencies]`. On Windows the plugin uses `windows-sys`;
  none of these crates are compiled into the Windows binary.
- `tauri-plugin-single-instance` 2.5.5 is the latest stable release (3.0.0-alpha.3 also still
  requires `zbus ^5.9`); upgrading `zbus` to 6.9 would require an upstream plugin release
  (semver-incompatible requirement) or a local fork/patch. No fixed upgrade exists for the
  three unmaintained crates.
- Risk on Linux builds: the advisory affects D-Bus message header handling in the
  single-instance D-Bus path; local single-user desktop use is limited exposure. Mitigation:
  upgrade `tauri-plugin-single-instance` as soon as it moves to `zbus ≥ 6.9` (or patch/fork it);
  the four advisories are accepted in `.cargo/audit.toml` so CI's `cargo audit` job passes and
  fails on any new advisory (see §11.4).
- `whisper.cpp` 1.8.3 is vendored via `whisper-rs-sys` 0.15.0; the known 2025–2026
  whisper.cpp CVEs are tracked in `plan.md` §10. The app loads only SHA-256-pinned official
  model files (hash verified at download and again before load); no user-supplied model files
  are parsed in-process.

## 6. Leak protocol (100 dictations)

Harness: `scripts/leak-test.ps1 -CsvOut "$env:TEMP\opencode\hinglish-leak.csv"` (run via the
test-WAV hook, Apex model, throwaway settings, isolated debug log; no microphone or real user
settings touched). Protocol per plan §12.4:

- 1 warm-up dictation (not counted) + **100 measured rounds**: 88 normal dictations, 10 cancel
  rounds (Ctrl+Alt+Esc during recording), 2 max-length rounds (`max_seconds=5` so the PTT hold
  hits the cap and stops without a release). Cancel and max-length rounds are spread evenly
  through the run.
- Samples every 10 rounds: Working Set, Private bytes, Handles, Threads (from the process
  object) and GPU (no per-process number via this driver; idle GPU use measured separately in
  §7). Process was not restarted for the whole run; total wall time 152 s.
- Checks at the end: warm-up text contains "Kal morning das baje meeting hai", every
  non-cancelled round logs `inject ok`, no injection/transcription errors, and cancel-chord
  register/unregister counts are equal.
- Harness note: the log reader opens the debug log with `FileShare.ReadWrite | Delete`.
  An earlier draft used `File.ReadAllText` (which opens without write sharing), which caused
  the app's next append-open to be skipped and one round to time out; the fix was verified by
  the clean full rerun below.

| Round | Kind | Working Set (MB) | Private (MB) | Handles | Threads | Elapsed (s) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| baseline | after model load | 149.8 | 1745.7 | 590 | 35 | 0.0 |
| 10 | normal | 150.7 | 1746.8 | 591 | 36 | 20.7 |
| 20 | normal | 150.8 | 1746.7 | 589 | 35 | 34.2 |
| 30 | normal | 150.9 | 1746.7 | 589 | 35 | 47.8 |
| 40 | normal | 150.8 | 1746.6 | 585 | 32 | 65.9 |
| 50 | normal | 150.8 | 1746.6 | 585 | 32 | 79.6 |
| 60 | normal | 150.9 | 1746.6 | 585 | 32 | 93.1 |
| 70 | normal | 151.1 | 1746.8 | 585 | 32 | 111.2 |
| 80 | normal | 151.1 | 1746.8 | 583 | 31 | 124.7 |
| 90 | cancel | 151.1 | 1746.7 | 579 | 29 | 137.9 |
| 100 | normal | 151.1 | 1746.8 | 579 | 29 | 152.0 |

Result: **PASS**

- Working Set 149.8 → 151.1 MB (**+1.3 MB** over 100 dictations; plateau at 151.1 MB from
  round 70 onward); Private bytes 1745.7 → 1746.8 MB (**+1.1 MB**; plateau at 1746.8 MB by
  round 70). No monotonic growth pattern: the step from baseline occurs at round 10 and then
  stays within ±0.3 MB.
- Handles 590 → 579 (−11) and threads 35 → 29 (−6): counts went down as idle worker/WebView
  threads expired; no handle or thread accumulation.
- Output accounting: 91 `inject ok` (88 normal + 2 max-length + 1 warm-up), 10 cancelled
  (each produced no injection and logged `recording cancelled`), 0 inject errors, 0 transcribe
  errors. Cancel chord: **101 registered / 101 unregistered** (exact balance).
- "Long session" note: the run keeps the same engine and model loaded for ~2.5 minutes and
  covers normal holds (~0.4–0.7 s STT each), cancelled captures, and hold-past-cap sessions
  stopped by `max_seconds`.

## 7. Performance (fresh measurements)

Measured on the final release exe (§4) with throwaway settings and the test-WAV hook, in a
separate process per case (`%TEMP%\opencode\perf-measure.ps1`):

| Case | Model load (start → `load_and_warm done`) | Idle Working Set | Idle Private | 5 s dictation STT (`transcribed elapsed_ms`) | PTT release → `inject ok` | Peak Working Set | Peak Private |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 5.00 s clip (`my_test.wav` + 1.33 s pad) | 3.56 s | 148.1 MB | 1741.1 MB | 415 ms | 470 ms | 149.5 MB | 1743.0 MB |
| 60.0 s clip (repeated Hinglish phrases) | 3.44 s | 148.3 MB | 1741.3 MB | 10,722 ms | 12,363 ms | 157.3 MB | 1749.9 MB |

- **GPU memory:** `nvidia-smi --query-compute-apps=pid,used_memory` reports `[N/A]` for
  GeForce/WDDM compute processes on this driver, so per-process VRAM could not be read that
  way. A separate idle probe on the same exe measured system GPU `memory.used` 1248 MB before
  launch → 2429 MB after the model finished loading (**+1181 MB**, including WebView2 and the
  loaded Apex model/context). The `GPU` column in §6 is blank for the same reason.
- **60 s clip** is ~9.4× the 5 s clip in audio length and 25.8× in STT time (10.7 s for 60 s
  audio ≈ 0.18 RTF); the extra time is the repeated-phrase 60 s decode, not microphone I/O.
  Working Set grows ~9 MB for the longer output, Private ~7 MB.
- **Cold model load** is ~3.4–3.6 s to a warm Vulkan engine on this machine (RTX 2050 4 GB,
  Apex q8_0).
- Phase 0a reference numbers (bench harness, 41 self-recorded phrases, Devanagari references;
  see `research/phase0a-results.md` and `plan.md` §5.3): Apex WER 27.5% / CER 18.2%, p50
  transcription 414 ms, 941 MB RSS, 0/3 silence hallucinations. The 5 s E2E latency here
  (415 ms) matches that p50. Note that the bench's 941 MB RSS and the app's 148 MB Working
  Set / 1741 MB Private bytes are different process surfaces (the app keeps a warm Vulkan
  context, GPU allocations are committed memory not resident Working Set, and WebView2 adds
  its own processes); both are reported rather than conflated.

## 8. Cross-platform guards and smoke-test status

- `#[cfg]` guards reviewed in `src-tauri/src/{foreground,injector,hotkey,worker,commands}.rs`
  and `crates/core/src/audio.rs` (cpal):
  - `foreground.rs`: Windows implementation (GetForegroundWindow, integrity level,
    `GetAsyncKeyState` modifier/key polling) is under `#[cfg(windows)]`; Linux X11 key-state
    polling (`QueryKeymap` + keyboard mapping via `x11rb`) is under `#[cfg(target_os =
    "linux")]`; macOS/other stubs return `None`/`false`. Foreground-window identity is still
    Windows-only (Linux returns `None`).
  - `injector.rs`: Notepad `WM_CHAR` path and raw Win32 clipboard (`win_clipboard`) are
    `#[cfg(windows)]`; paste uses `arboard` on other platforms and `Key::Meta` on macOS vs
    `Key::Control` elsewhere.
  - No Windows-only imports leak outside cfg blocks; `cargo clippy --workspace --all-targets
    --locked -- -D warnings` is clean on Windows for both library and binary targets.
- **Cross-platform single-key PTT:** originally single-key polling relied on
  `foreground::key_down`, whose non-Windows stub always returned `false`, so Linux users had
  to use a combo binding. This was fixed after v0.1.0 for Linux X11 sessions (see §12);
  macOS still uses the stub, and Wayland remains unsupported because `global-hotkey` is
  X11-only and Wayland has no global key-state API for regular clients.
- **Linux X11 / macOS builds and smoke tests were NOT run** (Windows-only machine, no
  GTK/WebKit or macOS SDK/Xcode). Plan §13's "Linux/macOS guards intact" is verified by code
  review and cfg structure only; a real cross-platform smoke test remains open.

## 9. E2E regression runs on the final installer build exe

All commands run from the repo root on 2026-12-27 against
`target\release\hinglish-voice-agent.exe` rebuilt by `scripts\build-installer.ps1`
(19:09 local). `scripts\build-app.ps1` / installer scripts overwrite that exe, so this list
is the regression evidence for the artifact in §4.

| Command | Result | Key evidence |
| --- | --- | --- |
| `.\scripts\e2e-test.ps1` (hold, RightCtrl, Apex) | PASS | Actual `Kal morning das baje meeting hai.`; log `ptt single key 0x00a3 Pressed` → `cancel chord … registered` → `record_session (test wav) start` → `Released` → `transcribed … elapsed_ms≈0.7 s` → `cancel chord … unregistered` → `inject ok` |
| `.\scripts\e2e-test.ps1 -Combo` | PASS | Combo `Ctrl+Alt+Space` Pressed/Released, same text and injection |
| `.\scripts\e2e-test.ps1 -Toggle` | PASS | Log `ptt toggle start` on first tap, `Released` ignored, second tap `ptt toggle stop`, then transcribe + inject |
| `.\scripts\e2e-test.ps1 -Toggle -Combo` | PASS | Same in toggle + combo mode |
| `.\scripts\e2e-test.ps1 -Cancel` | PASS | Actual empty; `shortcut … Escape Pressed` → `recording cancelled (test wav)` → chord unregistered; cancel log `cancelled=True registered=1 unregistered=1` |
| `.\scripts\e2e-quit.ps1` | PASS | Invokes `quit_app` via CDP while recording; log `quit: requested` → `cancel chord … unregistered` → `worker stopped` → `quit: worker stopped` → `quit: exiting`; process exited on its own |
| `.\scripts\e2e-undo.ps1` | ALL PASS | Round 1 dictates text; round 2 Ctrl+Alt+Z sends 33 backspaces; round 3 undo refused in a different window |
| `.\scripts\e2e-test.ps1 -Paste` | PASS | Actual text matches; clipboard sentinel `hinglish-e2e-sentinel` restored. Harness sets a text sentinel because the app intentionally refuses to overwrite non-text clipboard data |
| `.\scripts\e2e-test.ps1 -SettingsJson '{"app_overrides":[{"exe":"pwsh.exe","mode":"paste"}]}'` | PASS | Log `injecting: mode=type` → `inject: effective mode=paste` → `inject ok` |
| `.\scripts\e2e-test.ps1 -SettingsJson '{"punctuation":false}' -Expected "Kal morning das baje meeting hai"` | PASS | 32 chars, no trailing period |
| `.\scripts\e2e-test.ps1 -WordBank "das=10" -Expected "Kal morning 10 baje meeting hai."` | PASS | Word bank substitution applied |
| `.\scripts\e2e-word.ps1` | PASS | Injected into `WINWORD.EXE` document with expected text |
| `.\scripts\e2e-multi.ps1` | ALL PASS | 3 consecutive dictations each produced `Kal morning das baje meeting hai.` |
| `.\scripts\e2e-notepad.ps1` | PASS | Log `inject: used WM_CHAR (Notepad)` in Notepad temp file |
| `.\scripts\e2e-notepad.ps1 -Wav crates\bench\recordings\long_01.wav -Expected "Kal subah nau baje se gyaarah baje tak team ke saath sprint planning ki meeting hai aur usmen ham next release ke tasks discuss karenge."` | PASS | 12.00 s clip, 136 chars (`elapsed_ms=690`), exact match via Notepad `WM_CHAR` path |
| `.\scripts\e2e-test.ps1 -UseMic -ExpectEmpty` | PASS | Real microphone: `warm mic ready after 140 ms (captured=0.01s, device=Microphone Array (Realtek(R) Audio))`; PTT held 3 s in silence → `transcribed: audio=3.26s rms=0.0008 vad=Some(0) raw_chars=0 elapsed_ms=8`; nothing typed |
| `.\scripts\leak-test.ps1` | PASS | See §6 (101 rounds, memory plateau, balanced cancel chord) |
| `cargo test --workspace` | PASS | 65 core + 8 bench + 9 src-tauri = 82 tests, 0 failed |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS | Clean (only the pre-existing `whisper-rs-sys` build-script warning) |

Not rerun on this exe: `-SettingsJson '{"output_mode":"devanagari"}'` (needs the fallback
`large-v3-turbo-q8_0` model, covered by earlier Phase 3/4 runs and unit tests), the
real-microphone dictation accuracy run (microphone content is not deterministic in this
room; Phase 0a covers accuracy with recorded references), and the Linux/macOS smoke tests
(§8).

## 10. Remaining gaps / open items

1. **Held-out accuracy set**: the Phase 0a/Phase 0b accuracy numbers (Apex: 27.5% WER / 18.2%
   CER; turbo+converter: 31.4% WER / 19.7% CER) are measured on the same 41 self-recorded
   phrases that seeded parts of the converter dictionaries and word-bank examples. A fresh
   held-out set of new Hinglish phrases recorded after freezing the dictionaries is still
   needed for an unbiased release regression number; it requires new microphone recordings
   and cannot be synthesised here.
2. **Code signing certificate**: installer is unsigned (see §4); SmartScreen warning expected.
3. **Fresh-machine install / clean-VM test** and **Linux X11 / macOS smoke tests**: not run
   here (see §4/§8).
4. **macOS signing/notarisation**: `Info.plist` keys are present, but signing/notarisation
   needs an Apple Developer certificate on macOS.
5. **whisper.cpp pin**: vendored 1.8.3 via whisper-rs-sys 0.15.0; bump to 1.9.5+ when
   whisper-rs updates (tracked in plan §10); no user-supplied models are loaded in-process.
6. Optional later features (LLM spelling/punctuation, streaming partials, voice commands,
   Wayland, opt-in on-disk history) remain out of scope for v1.

## 11. CI and Linux packaging (2026-12-27)

GitHub Actions workflows were added for continuous integration and tagged releases. macOS is
intentionally skipped for now.

### 11.1 Workflows

- `.github/workflows/ci.yml` (triggers: `push` to `main`, `pull_request`, `workflow_dispatch`,
  and `workflow_call` for the release pipeline):
  - `fmt`: `cargo fmt --all -- --check` on `ubuntu-24.04`.
  - `frontend`: `npm ci` + `npm run build` (TypeScript check + Vite) on `ubuntu-24.04`.
  - `clippy-test` matrix (`ubuntu-24.04`, `windows-2022`): installs Linux GTK/WebKit/ALSA/
    libclang build deps, sets `LIBCLANG_PATH`, builds the frontend (needed by
    `tauri::generate_context!`), then runs
    `cargo clippy --workspace --all-targets --locked -- -D warnings` and
    `cargo test --locked --workspace` (82 tests; no models or recordings required).
  - `audit`: installs cargo-audit 0.23.0 (`--locked`) and runs `cargo audit`.
- `.github/workflows/release.yml` (triggers: `push` tags `v*`, `workflow_dispatch`):
  - `ci`: calls `ci.yml` as a reusable workflow, so builds only start after CI passes.
  - `windows` (`windows-2022`): installs Vulkan SDK 1.4.370.0 with the LunarG installer
    (`--root=C:\VulkanSDK\1.4.370.0 --accept-licenses --default-answer --confirm-command
    install`; `--accept-messages` and `--default-answer` are mutually exclusive in QtIFW),
    enables the `VBSCRIPT` optional feature via DISM when it is
    disabled (WiX `light.exe` needs it for MSI), sets `LIBCLANG_PATH=C:\Program Files\LLVM\bin`,
    then runs `npm run tauri -- build --features vulkan,custom-protocol --bundles nsis,msi`
    inside `cmd` after `vcvars64.bat` (VS 2022 Enterprise) with `CMAKE_GENERATOR=Ninja`, the
    same MSVC/Ninja path validated locally by `scripts/build-installer.ps1`.
  - `linux` (`ubuntu-24.04`): installs `build-essential cmake ninja-build pkg-config
    libclang-dev libgtk-3-dev libgtk-3-bin libwebkit2gtk-4.1-dev libayatana-appindicator3-dev
    librsvg2-dev libasound2-dev libvulkan-dev glslc patchelf libx11-dev`, sets `LIBCLANG_PATH`,
    then runs `npm run tauri -- build --features vulkan,custom-protocol --bundles
    appimage,deb,rpm,pacman`. Ubuntu 24.04's `glslc` 2023.8 is used for the Vulkan shaders
    (the vendored whisper.cpp patch only affects newer glslc/spirv-opt).
  - `arch` (`ubuntu-24.04`, needs `linux`): downloads the pacman source artifact and runs
    `makepkg --nodeps --noconfirm` as a non-root `builder` user inside `archlinux:base-devel`
    (installing `zstd` first, because the base image has no `zstd` binary) to produce
    `kaho-bin-0.1.0-1-x86_64.pkg.tar.zst`.
  - `release` (tags `v*` only): verifies the tag matches `src-tauri/tauri.conf.json`'s version,
    downloads all artifacts, writes `SHA256SUMS.txt`, and publishes a GitHub release with
    `gh release create --generate-notes` (notes prepended with the unsigned-Windows, Linux
    hotkey/glibc and Arch install notes).

All third-party actions are pinned by commit SHA (verified via the GitHub API and by fetching
`action.yml`/`package.json` at each SHA):

| Action | Version | Commit SHA |
| --- | --- | --- |
| `actions/checkout` | v7.0.1 | `3d3c42e5aac5ba805825da76410c181273ba90b1` |
| `actions/setup-node` | v7.2.0 | `8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce` |
| `actions/upload-artifact` | v7.0.2 | `cf430e030ddbb5b0abf93d22962f4752f3646cd9` |
| `actions/download-artifact` | v8.0.2 | `9000827ccba6bdab643e8b6fd33ac0654aef8333` |
| `Swatinem/rust-cache` | v2.9.3 | `d1527c8f67ef9af357290475d4af4b0fab8f12e0` |

The Rust toolchain (1.99.1 + rustfmt/clippy) comes from `rust-toolchain.toml` via `rustup show`;
Node 24 is installed with `actions/setup-node` (`cache: npm`).

### 11.2 Runner choices

- `ubuntu-24.04`: current LTS runner with CMake 3.31.6, Ninja, Clang and apt `glslc` 2023.8.
  `ubuntu-22.04` is deprecated (2026-09-17) and unsupported from 2027-04-17; `ubuntu-latest`
  has moved to Ubuntu 26.04. Artifacts built on 24.04 require glibc 2.39+ (Ubuntu 24.04+,
  Fedora 40+, current Arch); this is documented in the README and release notes.
- `windows-2022`: VS 2022 Enterprise 17.14, CMake 3.31.6, Ninja 1.13.2, WiX 3.14.1.8722,
  LLVM 20.1.8. `windows-latest` now points at Windows Server 2025 with VS 2026 and CMake 4.5;
  pinning 2022 matches the locally validated toolchain.
- Vulkan SDK 1.4.370.0 is pinned on Windows (same version validated locally; `glslc` reports
  shaderc v2026.5-rc1). Linux uses distro `libvulkan-dev` + `glslc`.

### 11.3 Bundle metadata and Linux dependencies

`src-tauri/tauri.conf.json` now sets `publisher`, `homepage`, `copyright`, `category`
(`Productivity`), `shortDescription`, `longDescription` and `license` (`MIT`), plus explicit
runtime dependencies (Tauri's deb/rpm/pacman bundlers do not compute them automatically):

- `bundle.linux.deb.depends`: `libwebkit2gtk-4.1-0`, `libgtk-3-0t64 | libgtk-3-0`,
  `libayatana-appindicator3-1`, `libasound2t64 | libasound2`, `libvulkan1`, `librsvg2-2`
  (alternatives bridge Ubuntu 22.04/24.04 and Debian 12/13 names; `section: utils`).
- `bundle.linux.rpm.depends`: `webkit2gtk4.1`, `gtk3`, `libappindicator-gtk3`, `alsa-lib`,
  `vulkan-loader`, `librsvg2`.
- `bundle.linux.pacman`: `pkgname: kaho-bin` (provides/conflicts `kaho`), `pkgrel: 1`,
  maintainer, depends `webkit2gtk-4.1`, `gtk3`, `libayatana-appindicator`, `alsa-lib`,
  `vulkan-icd-loader`, `librsvg`.

Tauri's pacman target emits `Kaho_<ver>_x86_64.tar.gz`, `PKGBUILD` and `.SRCINFO` (not a
`.pkg.tar.zst`); the `arch` job repackages them with `makepkg`. Release assets are the NSIS
`.exe`, MSI, AppImage, `.deb`, `.rpm`, `kaho-bin-*.pkg.tar.zst`, the pacman `.tar.gz`,
`PKGBUILD`, `.SRCINFO` and `SHA256SUMS.txt`.

### 11.4 cargo audit configuration

Originally `.cargo/audit.toml` ignored four advisories reviewed in §5 (zbus 5.19.0 /
zvariant 5.15.1 / unmaintained crates). Since 2026-12-30 (see §15) `zbus` is upgraded to
5.19.2 and `zvariant` to 5.15.2, which fixes `RUSTSEC-2026-0724`, `RUSTSEC-2026-0740` and
`RUSTSEC-2026-0741`; the config now ignores only the three unmaintained-crate warnings
(`RUSTSEC-2026-0370` zvariant, `-0371` zbus_names, `-0372` zvariant_derive). The latest plugin
releases (2.5.5 and 3.0.0-alpha.3) still require `zbus ^5.9`, so those three have no fixed
upgrade yet. `cargo audit` exits 0 locally; any new advisory fails CI.

### 11.5 Validation performed

- `actionlint` 1.7.12: clean on both workflows.
- Every bash `run:` block passed `bash -n`; every PowerShell `run:` block parsed with the
  PowerShell AST parser; the Windows `cmd` build step was checked manually. The release
  asset-collection and `gh release create` argument construction were simulated with dummy
  files.
- `tauri info` parses the updated `tauri.conf.json`; bundle output names were checked against
  tauri-bundler v2.13.1 source (`Kaho_<ver>_amd64.{AppImage,deb}`, `Kaho-<ver>-1.x86_64.rpm`,
  `Kaho_<ver>_x86_64.tar.gz`).
- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D
  warnings`, `cargo test --locked --workspace` (82 passed) and `cargo audit` all pass locally.
- `cargo fmt --all` was applied to 19 previously unformatted Rust files (formatting only).
- The Windows bundle command from the workflow (`npm run tauri -- build --features
  vulkan,custom-protocol --bundles nsis,msi`) was run locally against the updated
  `tauri.conf.json` (target dir `D:\t`, Ninja/vcvars): exit 0, producing
  `Kaho_0.1.0_x64-setup.exe` (8,926,153 bytes) and `Kaho_0.1.0_x64_en-US.msi` (39,362,560
  bytes). The previously documented artifacts in `target\release\bundle` (§4) were left
  untouched.

### 11.6 Not yet verified

- The workflows have not been executed on GitHub yet (no push/tag run in this session); the
  first tag run should be watched for runner-specific issues (Vulkan SDK install time, VBSCRIPT
  state on `windows-2022`, the VS 2022 Enterprise `vcvars64.bat` path on the runner, AppImage
  bundling on Ubuntu 24.04, `makepkg` in the Arch container).
- The Windows CI test command (`cargo test --locked --workspace`) was validated locally in a
  fresh target dir with the default Visual Studio CMake generator and no vcvars/Vulkan env
  (82 tests passed in 3m04s), matching the `clippy-test` job's Windows leg.
- Linux GUI smoke test (X11), AppImage launch, and installing the `.deb`/`.rpm`/Arch package on
  real systems remain open.
- Windows MSI/NSIS artifacts from CI remain unsigned.

### 11.7 First `v0.1.0` run (2026-12-27)

The first tag run ([run 52132957705](https://github.com/pritamdev-bit/Kaho/actions/runs/52132957705))
validated most of the pipeline:

- CI gate: all five jobs passed (fmt, frontend, clippy + tests on Ubuntu 24.04 and
  Windows Server 2022, cargo audit).
- Linux job: passed; produced `linux-bundles` (AppImage, `.deb`, `.rpm`, ~120 MB) and
  `pacman-src` (`Kaho_0.1.0_x86_64.tar.gz`, `PKGBUILD`, `.SRCINFO`).
- Arch job: passed; produced `arch-package` (`kaho-bin-0.1.0-1-x86_64.pkg.tar.zst`, ~11 MB)
  via `makepkg` in `archlinux:base-devel`.
- Windows job: failed at "Install Vulkan SDK 1.4.370.0" before building. The LunarG QtIFW
  installer rejects `--accept-messages` together with `--default-answer` ("The following
  options are mutually exclusive: accept-messages, default-answer."). Reproduced locally with
  the same installer; the fix removes `--accept-messages` (matching the flags used by other
  projects' CI). The release job was skipped because Windows failed, so no GitHub release was
  published.

The fix was committed and the `v0.1.0` tag was moved to the fixed commit to re-run the
pipeline.

Second `v0.1.0` run ([run 52138801524](https://github.com/pritamdev-bit/Kaho/actions/runs/52138801524)):

- CI gate, Linux job and Arch job passed again; the Windows job got past the Vulkan SDK
  install (step succeeded) but failed at "Enable VBSCRIPT optional feature (WiX MSI)".
- Cause: VBScript is built into Windows Server 2022; the `VBSCRIPT` Feature on Demand only
  exists on Windows 11 24H2 / Windows Server 2025+. `dism /get-featureinfo /featurename:VBSCRIPT`
  fails on `windows-2022`, and the step's error handling / trailing `$LASTEXITCODE` turned that
  into a step failure even though no action was needed.
- Fix: the step now treats an unknown `VBSCRIPT` feature as "built-in VBScript will be used",
  enables the feature only when DISM reports it as disabled, and ends with `exit 0` so a
  non-zero DISM exit code cannot fail the step. The MSI build itself still fails loudly if
  VBScript is genuinely unavailable.

Third `v0.1.0` run ([run 52140327261](https://github.com/pritamdev-bit/Kaho/actions/runs/52140327261)):

- CI gate, Windows job (Vulkan SDK install, VBSCRIPT step, NSIS + MSI build, bundle
  verification, upload), Linux job and Arch job all passed.
- The release job failed at "Collect release assets and checksums": `actions/upload-artifact`
  stores files relative to their least common ancestor, so artifacts uploaded from multiple
  bundle folders arrived as `dist/nsis/...`, `dist/msi/...`, `dist/appimage/...`,
  `dist/deb/...`, `dist/rpm/...` and the flat glob checks did not match.
- Fix: flatten nested files into `dist/` (and remove the empty folders) before checking
  patterns and writing `SHA256SUMS.txt`.

Fourth `v0.1.0` run ([run 52142266411](https://github.com/pritamdev-bit/Kaho/actions/runs/52142266411)):

- All jobs passed: CI gate, Windows NSIS + MSI, Linux AppImage/deb/rpm/pacman source, Arch
  `.pkg.tar.zst`, and the release job.
- Published release: <https://github.com/pritamdev-bit/Kaho/releases/tag/v0.1.0> with
  `Kaho_0.1.0_x64-setup.exe` (8.52 MB), `Kaho_0.1.0_x64_en-US.msi` (21 MB),
  `Kaho_0.1.0_amd64.AppImage` (86.9 MB), `Kaho_0.1.0_amd64.deb` (14.4 MB),
  `Kaho-0.1.0-1.x86_64.rpm` (14.4 MB), `kaho-bin-0.1.0-1-x86_64.pkg.tar.zst` (10.9 MB),
  `Kaho_0.1.0_x86_64.tar.gz` (14.4 MB), `PKGBUILD`, `.SRCINFO` and `SHA256SUMS.txt`.
- Verified the downloaded NSIS and MSI assets against `SHA256SUMS.txt` (hashes match) and
  confirmed the MSI contains `app.cab` with the 70.7 MB app payload.
- GitHub renames the hidden `.SRCINFO` release asset to `default.SRCINFO` on upload; rename
  it back to `.SRCINFO` if publishing the `PKGBUILD` to the AUR. The `pacman-src` Actions
  artifact keeps the original `.SRCINFO` name.

## 12. Linux X11 single-key PTT (post-v0.1.0)

The v0.1.0 release notes told Linux users to use a combo binding because single-key polling
was Windows-only. That was a real UX gap: the default `RightCtrl` binding did nothing on
Linux. It is now implemented for Linux X11 sessions.

- `src-tauri/src/foreground.rs` gained a `#[cfg(target_os = "linux")]` implementation using
  `x11rb` 0.13 (already in the dependency graph via `enigo`/`arboard`/`global-hotkey`):
  - connects lazily to `$DISPLAY` (`x11rb::connect(None)`), reads the keyboard mapping
    (`get_keyboard_mapping`) once and caches keysym -> keycode lookups;
  - `key_down(vk)` maps the app's Win32 virtual-key codes to X11 keysyms
    (`VK_RCONTROL` -> `Control_R`, `VK_RMENU` -> `Alt_R`/`ISO_Level3_Shift`/`Meta_R`,
    `VK_F7`..`VK_F10`, `VK_PAUSE`, left/right modifiers) and checks the pressed-key bitmap
    returned by `query_keymap`;
  - `modifiers_down()` checks Ctrl/Alt/AltGr/Shift/Super/Meta, so the pre-injection modifier
    wait also works on Linux;
  - connection failures (no X11 display, e.g. Wayland) are logged once and retried at most
    every 5 seconds, so the 10 ms polling thread does not spin on failed connects;
  - `foreground_info()`/`current_integrity()` still return `None` on Linux (blocklist, UIPI,
    per-app overrides and same-window undo remain Windows-only).
- `src-tauri/Cargo.toml` adds `x11rb = "0.13"` under
  `[target.'cfg(target_os = "linux")'.dependencies]`; `Cargo.lock` only gains the dependency
  edge (x11rb 0.13.2 was already locked).
- Unit tests in `foreground.rs` (run on Linux CI) cover the VK -> keysym mapping and the
  X11 keymap bit layout.
- Validation: the Linux module was extracted into a scratch crate and type-checked/clippy'd
  with `-D warnings` on Windows against x11rb 0.13.2 (2 tests passed); the ubuntu-24.04 CI
  job compiles and tests the real crate. A real Linux X11 GUI smoke test (holding Right Ctrl
  and dictating) is still open.
- Wayland: `global-hotkey` 0.8 is X11-only (no portal/Wayland backend), and Wayland does not
  expose global key state to regular clients. Kaho on Linux therefore requires an X11
  session for now; Wayland support (e.g. XDG GlobalShortcuts portal) remains future work.
- Release notes in `.github/workflows/release.yml` and the README were updated accordingly.

Shipped in **v0.1.1** (version bumped in `Cargo.toml`, `src-tauri/Cargo.toml`, `Cargo.lock`,
`package.json`, `package-lock.json` and `src-tauri/tauri.conf.json`); the `v0.1.1` tag rebuilds
all Windows and Linux packages with the Linux X11 single-key PTT fix.

## 13. Wayland support and silence-hallucination fix (2026-12-28)

### 13.1 Silence hallucinations ("nan", "ja ja ja")

Root cause: the app never downloaded the Silero VAD model (`ggml-silero-v6.2.0.bin`). The
Model Manager UI filters to Whisper models, and `load_engine` silently skipped VAD when the
file was missing, so Whisper decoded silence directly. Reproduced with the bench harness:
`silence_01/02/03.wav` and synthetic noise with `--no-vad` all produced `"nan"` (and `"n"`),
while the same files with VAD produced `vad_segments=0` and empty text.

Fixes:

- `worker.rs` `load_engine` now auto-downloads the pinned Silero VAD model (885 KB, SHA-256
  verified, 15 s timeout via new `models::download_model_with_timeout`) when `vad` is enabled.
- `engine_affecting_changed` now also reloads the engine when `vad_threshold` changes.
- Near-silence RMS gate in `transcribe_and_inject` (`rms < 0.002` → "No speech detected").
- `stt.rs` drops decoded segments where `no_speech_prob > 0.6 && avg_token_prob < 0.4`
  (whisper.cpp's no-speech rule) and adds `Transcript::is_likely_hallucination(audio_rms)`:
  repeated-token loops ("ja ja ja") on quiet/short audio, lone "nan"/"n" on quiet/short audio
  or when VAD is unavailable, and low-confidence short outputs. `Transcript` now also records
  `vad_speech_s` (total speech duration from Silero VAD).
- Bench JSON now includes `audio_rms`, `vad_speech_s`, `segments`, `likely_hallucination` and
  `injectable` for diagnostics.

Validation with the Vulkan bench build (Apex q8_0):

| Input | VAD | raw | rms | vad_segments | likely_hallucination | injectable |
| --- | --- | --- | ---: | ---: | --- | --- |
| `silence_01.wav` | off | `nan` | 0.0000 | – | true | false |
| `silence_01.wav` | on | `` | 0.0000 | 0 | false | false |
| `noise_0.060.wav` (white noise) | off | `nan` | 0.0600 | – | true | false |
| `noise_0.060.wav` | on | `` | 0.0600 | 0 | false | false |
| `my_test.wav` | on/off | `Kal morning das baje meeting hai.` | 0.1025 | 1 | false | true |
| `long_01.wav` | on/off | `Kal subah nau baje se ...` | 0.0751 | 2 | false | true |

Unit tests in `stt.rs` cover the hallucination guard; 69 core tests pass.

### 13.2 Wayland support (F-keys, portals, CLI)

- `src-tauri/src/wayland.rs` (Linux only, `zbus` 5 + `x11rb` already in the dependency graph):
  - session detection via non-empty `WAYLAND_DISPLAY`;
  - `effective_hotkey`: modifier-only keys (Right Ctrl/Right Alt/...) fall back to **F9** on
    Wayland; F8/F9/F10/End/Pause and combos are supported;
  - `portal_trigger`: converts Kaho hotkeys to XDG shortcuts-spec triggers (`F9`,
    `CTRL+ALT+space`, ...);
  - GlobalShortcuts portal: creates a session, binds `dictation` with the preferred trigger,
    listens for `Activated`/`Deactivated` on a dedicated D-Bus connection and calls
    `ptt_pressed`/`ptt_released`; status is exposed to Settings; changing the hotkey closes the
    old session and rebinds;
  - Wayland paste: `wl-copy` + Ctrl+V via `wtype -M ctrl -k v -m ctrl` (wlroots/Hyprland/Sway/
    niri) or the RemoteDesktop portal (`CreateSession`/`SelectDevices` with keyboard +
    `persist_mode=2`/`Start`/`NotifyKeyboardKeycode` for Ctrl+V, evdev keycodes 29/47), with a
    persisted restore token in `$XDG_DATA_HOME/kaho/remote-desktop-token` (0600); falls back to
    "Copied to clipboard — press Ctrl+V".
- `src-tauri/src/cli.rs`: owner-only Unix socket (`$XDG_RUNTIME_DIR/kaho.sock`, 0600) and CLI
  commands `hinglish-voice-agent dictation start|stop|toggle|cancel`; `main.rs` handles the CLI
  before starting Tauri; `WorkerCommand::ToggleRecording` starts when idle and stops when
  recording. Works on X11 too.
- `lib.rs`: on Wayland skips X11 global-shortcut grabs and the polling thread, starts the CLI
  listener and the GlobalShortcuts portal; `CancelGuard` is a no-op on Wayland; quit closes
  portal sessions and removes the socket.
- `commands.rs`: `save_settings` rejects modifier-only hotkeys on Wayland, updates state and
  rebinds the portal; new `get_platform_info` command returns OS, Wayland flag, effective
  hotkey, portal status and `wtype`/`wl-copy` availability.
- `injector.rs`: on Wayland `inject()` delegates to `wayland::paste_text`; new
  `InjectError::Wayland` (Linux only).
- `hotkey.rs`/`foreground.rs`: added `End` (VK_END / XK_End) and `is_modifier_only`.
- Settings UI (`index.html`, `src/main.ts`): on Wayland the PTT select offers F9 (default),
  F8, F10, End, Pause and Ctrl+Alt+Space; shows portal status and desktop-specific binding
  hints; disables the X11-only undo/cancel selects.
- Packaging: `wl-clipboard` added to deb/rpm/pacman depends; `wtype` added as deb/rpm
  recommends and pacman optdepends.

Validation: `wayland.rs` was type-checked and clippy'd (`-D warnings`) in a scratch crate on
Windows against zbus 5.19.0 (2 unit tests pass); Windows `cargo clippy --workspace
--all-targets --locked -- -D warnings` and `cargo test --locked --workspace` (86 tests) pass;
the ubuntu-24.04 CI job compiles and tests the real Linux code.

Not yet verified: a real Wayland session smoke test (KDE Plasma/GNOME/Hyprland/Sway/niri),
portal consent dialogs, RemoteDesktop paste, and GNOME 46 manual custom-shortcut setup.
Wayland foreground-window checks, undo/cancel shortcuts and clipboard restore remain open.

## 14. Getting Started wizard and sidebar Settings (2026-12-28)

### 14.1 First-run Getting Started wizard

First launch (settings file missing `onboarding_completed`, including existing v0.1/v0.2
settings files, which get the wizard once after upgrading) now opens a three-step wizard in the
settings window instead of the settings form:

1. **Welcome** - explains local Hinglish dictation and asks the user to check their system.
2. **System & model** - new `check_system` command (`src-tauri/src/system.rs`) probes the
   machine:
   - Windows: CPU name from the registry, `GlobalMemoryStatusEx` for RAM, display-adapter
     class subkeys (`0000`..`0007`, preferring the adapter with the largest dedicated memory,
     so laptops with an iGPU + dedicated GPU pick the dedicated one), `LoadLibraryW("vulkan-1.dll")`
     for Vulkan loader availability.
   - Linux: `/proc/cpuinfo`, `/proc/meminfo`, `/sys/class/drm/card*/device/vendor` and standard
     `libvulkan.so.1` paths (also `LD_LIBRARY_PATH`).
   - Recommendation rules (pure, unit-tested): Vulkan + >= 4 GB RAM (or unknown RAM) ->
     `apex-hinglish-q8_0`; Vulkan + < 4 GB RAM -> `small-q8_0`; no Vulkan + >= 8 GB RAM ->
     `medium-q8_0`; otherwise `small-q8_0`.
   - The wizard shows System / CPU / Memory / Graphics cards with the recommendation and reason.
   - On a fresh machine the recommended model downloads automatically with the existing
     `download_model` progress events, byte counts and SHA-256 verification. If a model is
     already installed (for example replaying the guide), it is reused without downloading.
   - **Use a different model** opens a picker of all Whisper models; selecting an uninstalled
     model shows an explicit download button. Download failure shows Retry and Skip for now
     (Skip finishes setup with the model missing; Settings -> Models then offers the
     recommendation with a one-click Download button).
3. **How to use** - shows the effective push-to-talk key (Windows/X11 `Right Ctrl`, Wayland
   `F9`), a 3-step dictate/release/settings walkthrough, undo/cancel shortcuts (hidden on
   Wayland with a portal/CLI hint), toggle mode and privacy.

`finish_onboarding` persists `onboarding_completed: true` and the chosen model in
`settings.json`, updates `AppState`, and sends `WorkerCommand::ReloadSettings` so the worker
loads the model immediately. `save_settings` preserves the existing `onboarding_completed` flag
so editing Settings can never reset onboarding. **Run setup guide again** in the sidebar
replays the wizard (already-installed models are reused; saving keeps onboarding complete).
The Settings schema gains `onboarding_completed` (default `false`) and `src-tauri/Cargo.toml`
adds the `Win32_System_Registry`, `Win32_System_SystemInformation` and
`Win32_System_LibraryLoader` windows-sys features.

Worker reload: `ReloadSettings` (and the post-session drain) now also retries
`load_and_warm` when the engine is `None` and the configured model file exists. `download_model`
sends a reload when the downloaded model is the currently configured one, so a model that was
missing at startup loads as soon as its download completes.

Startup race found and fixed: the settings webview can begin invoking commands before Tauri's
setup hook has called `app.manage(AppState)` ("state not managed for field `state` on command
`get_settings`"). The frontend now retries commands that fail with "state not managed" for up
to 3 s (`invokeWhenReady`), so the first screen never shows a spurious load error.

### 14.2 Sidebar Settings

`index.html`, `src/main.ts`, `src/onboarding.ts`, `src/types.ts` and `src/styles.css` were
restructured:

- Left sidebar: logo + status chip, six nav items (**Dictation**, **Models**, **Audio &
  speech**, **Typing & apps**, **Word bank**, **Privacy & data**), Save Settings + save result,
  and **Run setup guide again**. The right side shows one panel at a time with a page title,
  subtitle and scrollable content.
- The old model-manager `<dialog>` was removed. **Models** is a full panel with a
  recommendation banner (one-click **Download recommended**), an active-model dropdown limited
  to installed models, and all model cards with Download / Re-download / Delete and live
  progress; the models folder path is shown.
- **Dictation** keeps push-to-talk, activation, undo/cancel shortcuts, language, output, max
  recording, capitalization/punctuation, and an active-model summary with **Manage models**.
- **Audio & speech** holds microphone + VAD threshold + VAD toggle with the silence/VAD
  explanation; **Typing & apps** holds injection mode, paste delay, blocklist and per-app
  overrides; **Word bank** has the full-height word list; **Privacy & data** holds the privacy
  note, Clear Last Dictation and the scratchpad.
- Settings window default size is now 1120x840 (min 860x620) to fit the sidebar.
- `build.rs` app manifest and `capabilities/settings.json` now include `get_platform_info`
  (previously missing), `check_system` and `finish_onboarding`.

### 14.3 Validation

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`
  and `cargo test --locked --workspace` pass on Windows: 69 core + 8 bench + 13 src-tauri = **90
  tests** (new: 3 system recommendation tests, 2 onboarding serialization tests). Linux
  `system.rs` module was type-checked/clippy'd in a scratch crate; CI compiles the real Linux
  code on `ubuntu-24.04`.
- `npm run build` (tsc + Vite) passes; `actionlint` passes on both workflows.
- Release exe UI verified through WebView2 CDP + screenshots on this machine:
  - Fresh `{}` settings opened the Welcome wizard (not Settings). System check reported
    Windows/x86_64, AMD Ryzen 5 7535HS (12 logical cores), 15.2 GB RAM, NVIDIA GeForce RTX 2050,
    Vulkan available; recommended `apex-hinglish-q8_0`.
  - With a temp empty models dir, the recommended model download started automatically:
    at 3.5 s it showed "Downloading apex-hinglish-q8_0... 3% - 24.7 MB of 833.7 MB", with the
    model picker/Back/Continue disabled.
  - With `apex` already installed (hardlink) the wizard showed Installed & verified without
    downloading; selecting `tiny-q8_0` downloaded and verified 42 MB in 8.0 s, then Finish
    saved `model: "tiny-q8_0"`, `onboarding_completed: true`, and the worker loaded tiny ("Idle
    - Ready").
  - **Run setup guide again** replayed Welcome -> System & model (Installed) -> How to use ->
    Finish and returned to Settings with `saveResult` empty.
  - Download-failure path (models dir under a file): error panel appeared with Retry and Skip
    for now; Skip saved onboarding completed with the model missing, Settings showed the
    worker's model-missing error and Models showed **Download 834 MB**.
  - Changing model in Settings -> Models to `large-v3-turbo-q8_0` + Save Settings persisted
    `onboarding_completed: true` and reloaded the worker to "Idle - Ready".
  - Default E2E `scripts/e2e-test.ps1` PASS (worker/typing path unchanged).
- Linux and Wayland UI flows were not run locally (Windows-only machine); `ubuntu-24.04` CI
  compiles/tests the Linux backend. Real Linux X11/Wayland GUI checks remain open.

Shipped in **v0.3.0** (`102adbf`, tag `v0.3.0`): the release workflow passed (CI gate, Windows
NSIS + MSI, Linux AppImage/deb/rpm/pacman source, Arch `.pkg.tar.zst`, release) and published
the packages plus `SHA256SUMS.txt`; the downloaded NSIS installer hash matches `SHA256SUMS.txt`
(`57fbd568...4b897`).

## 15. Microphone picker fix (2026-12-30)

Reported issue: changing the microphone in Settings did not change what Kaho recorded; the
user had to change the Windows default input device instead.

Root causes addressed:

- **Choice was not applied until Save Settings** - the dropdown only updated form state, so
  selecting a mic and closing/hiding Settings (or testing immediately) kept the old warm
  stream. The picker now has a `change` handler that calls a new `set_input_device` command
  (validated, persisted atomically, sends `WorkerCommand::ReloadSettings`) and shows
  "Microphone applied: ..." next to the dropdown.
- **Worker did not reopen the microphone on change** - after `warm = None`, the new device was
  only opened on the next push-to-talk. `ReloadSettings` (and the post-session drain) now
  reopens the warm stream on the selected device immediately when `input_device` changes, so
  the very next dictation uses it with no extra startup latency.
- **Device selection used friendly names** - matching was a case-insensitive substring on the
  display name, which is ambiguous with duplicate or overlapping names and breaks if Windows
  renames an endpoint (and `Settings::validate` truncated selectors at 200 chars). cpal's
  stable `DeviceId` (`wasapi:{...}`, `alsa:...`) is now stored as `input_device`; selection
  prefers exact id, then exact name (case-insensitive, for legacy settings), then substring
  (CLI `--device`). `CaptureDeviceInfo` exposes `id`, the UI option values use it, legacy
  name-based settings resolve to the matching device's id on load, and the validation limit is
  512 chars.
- **No visibility when opening the wrong/fallback device** - `open_recorder` now logs the
  device actually opened (`input device opened: ...`) or the system-default fallback, and
  `set_input_device` logs the change. `hinglish-bench devices` output still shows names; ids
  are visible in Settings option values / debug log.

Validation on this Windows machine (release exe + WebView2 CDP + debug log):

- `list_input_devices` returns ids `wasapi:{0.0.1.00000000}.{guid}` and the four real devices.
- Fresh launch with `input_device: ""`: warm mic opened `Headset (realme Buds Wireless 3)`
  (system default).
- Selecting `Microphone (Kreo Owl Audio)` in the Audio & speech dropdown:
  `Microphone applied: Microphone (Kreo Owl Audio).` immediately; JSON stores its device id;
  log shows `input device changed: wasapi:{...}` then `input device opened: Microphone (Kreo
  Owl Audio)` and `warm mic ready after 101 ms (... device=Microphone (Kreo Owl Audio))`.
- Selecting `Headset (realme Buds Wireless 3)`: log shows `input device opened: Headset (...)`.
- Selecting `System default`: value `""` saved; log shows `input device changed: system
  default` and `input device opened: Headset (...)`.
- Legacy settings with `input_device: "Microphone (Kreo Owl Audio)"`: startup opens Kreo
  (`warm mic ready ... device=Microphone (Kreo Owl Audio)`) and the UI resolves the dropdown to
  its stable id.
- Unit tests: `audio::tests::device_match_prefers_id_then_exact_name_then_substring` (duplicate
  names, id precedence, legacy names, substring, missing); total tests 70 core + 8 bench + 13
  src-tauri = **91**. `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked --
  -D warnings`, `npm run build` pass. Default E2E re-run after the change (PASS).

Not verified on this run: real speech through each physical microphone (only device-open
identity and level logging are checked; no human speaking test), and Linux/PulseAudio device
ids (CI compiles/tests the Linux code; backend uses cpal's Linux `DeviceId` the same way).

### 15.1 Dependency audit refresh (2026-12-30)

The advisory database refreshed on 2026-12-29 with two new medium zbus/zvariant DoS advisories
(`RUSTSEC-2026-0740` zbus 5.19.0, `RUSTSEC-2026-0741` zvariant 5.15.1). `cargo update -p zbus
--precise 5.19.2` pulled zbus/zbus_macros 5.19.2, zvariant 5.15.2 and zvariant_utils 4.2.1
(all compatible with `tauri-plugin-single-instance` 2.5.5's `zbus ^5.9`). This also fixes the
earlier `RUSTSEC-2026-0724` (patched in `^5.19.1`). `.cargo/audit.toml` now ignores only the
three unmaintained-crate warnings (`RUSTSEC-2026-0370` zvariant, `-0371` zbus_names, `-0372`
zvariant_derive); `cargo audit` exits 0 with only the non-fatal yanked `field-offset` warning
reported. Shipped in v0.3.1.

Shipped in **v0.3.1** (`46bf19b`, tag `v0.3.1`): release workflow passed (CI gate, Ubuntu
AppImage/deb/rpm/pacman, Arch `.pkg.tar.zst`, Windows NSIS+MSI, release). Downloaded NSIS
installer hash matches `SHA256SUMS.txt` (`ed4c5b10...f1234c`).

## 16. v0.3.1 crash on model load (illegal instruction / AVX-512) - 2026-12-30

Report: after updating and starting the voice-model download, the installed app kept crashing.

Diagnosis from the user's machine:

- `%APPDATA%\com.hinglish.voiceagent\models` contained the downloaded Apex model (874,188,075
  bytes) and Silero VAD (885,098 bytes); `settings.json` was absent (onboarding never finished).
- `%LOCALAPPDATA%\CrashDumps` had six `hinglish-voice-agent.exe.*.dmp` files (22:00-22:05).
  Windows Application log (Event ID 1000): `hinglish-voice-agent.exe` version `0.3.1.0`,
  exception code **`0xc000001d` (STATUS_ILLEGAL_INSTRUCTION)**, fault offset **`0x9db201`**.
- `dumpbin /disasm` of the installed v0.3.1 exe at `0x1409DB201`:
  `vmovups zmm0, zmmword ptr [140D84640h]` - an **AVX-512** instruction. The same function in
  the local build used `vmovups ymm0, ...` (AVX2). The CPU (AMD Ryzen 5 7535HS, Zen 3) has
  AVX2/FMA/F16C but **no AVX-512**, so it faults on the first AVX-512 instruction when the
  worker loads the model after the download completes.
- Root cause: `vendor/whisper-rs-sys/build.rs` left ggml's `GGML_NATIVE` at its default `ON`.
  On MSVC, ggml's `FindSIMD.cmake` detects the **build runner's** CPU features; the GitHub
  Actions `windows-2022` runner used for v0.3.1 exposed AVX-512, so CMake compiled ggml-cpu
  with `/arch:AVX512`. Local builds on the Zen 3 laptop only ever enabled AVX2, which is why
  local testing (including the v0.3.0/v0.3.1 onboarding download checks) never crashed.

Fix (`vendor/whisper-rs-sys/build.rs`, local patch):

```rust
.define("GGML_NATIVE", "OFF")
.define("GGML_SSE42", "ON")
.define("GGML_AVX", "ON")
.define("GGML_AVX2", "ON")
.define("GGML_BMI2", "ON")
.define("GGML_AVX_VNNI", "OFF")
.define("GGML_AVX512", "OFF")
.define("GGML_AVX512_VBMI", "OFF")
.define("GGML_AVX512_VNNI", "OFF")
.define("GGML_AVX512_BF16", "OFF")
```

This pins the portable x86-64 baseline (AVX2/FMA/F16C/BMI2; Intel Haswell 2013+ / AMD Zen+)
and makes builds independent of the host/runner CPU. Rust code was already at the default
x86-64 baseline (no `target-cpu=native` anywhere).

Validation:

- Local rebuild CMake cache: `GGML_NATIVE=OFF`, `GGML_AVX/AVX2/BMI2/SSE42=ON`,
  `GGML_AVX512*=OFF`; `build.ninja` contains `/arch:AVX2` and no `/arch:AVX512`.
- Local exe disassembly at the same address now uses `vmovups ymm0` (AVX2).
- Local exe loads Apex on the Zen 3 machine (`load_and_warm done`, warm mic ready, stays
  alive); default E2E `scripts/e2e-test.ps1` PASS; 91 tests pass, clippy/fmt/audit clean.
- CI-built v0.3.2 Windows exe is verified after the release run (see below) by running it on
  this AVX-512-free laptop and checking the downloaded model loads without crashing.
- Requirement documented in README: x86-64 CPU with AVX2/FMA/F16C (Intel Haswell 2013+ /
  AMD Zen+); no AVX-512 needed.

Note for upgrading from the crashing build: the downloaded models in
`%APPDATA%\com.hinglish.voiceagent\models` are valid and reused; no re-download is needed.

Shipped in **v0.3.2** (`c7859ff`, tag `v0.3.2`): release workflow passed (CI gate, Ubuntu
AppImage/deb/rpm/pacman, Arch `.pkg.tar.zst`, Windows NSIS+MSI, release). Verified the
CI-built Windows binary on the AVX-512-free Ryzen 5 7535HS: downloaded
`Kaho_0.3.2_x64-setup.exe` (SHA-256 matches `SHA256SUMS.txt`), extracted
`hinglish-voice-agent.exe` (70,799,360 bytes, version 0.3.2) and launched it against the
downloaded Apex model with a throwaway settings file: `load_and_warm done`, warm mic ready,
process still alive (no `0xc000001d` crash). The user's already-downloaded models in
`%APPDATA%\com.hinglish.voiceagent\models` are reused, so no re-download is needed.

## 17. Fragment-aware trailing full stops (2026-12-31)

Request: do not add a full stop (`.`) for 2-3 word utterances or incomplete sentences, while
keeping the existing punctuation for complete sentences and multi-sentence dictations.

Problem: whisper/Apex frequently emits a trailing period even for short phrases and fragments
(`Haan.`, `Theek hai.`, `Kal morning 10 baje meeting.`). `format::finalize_text` previously
passed punctuation through unchanged when Punctuation was on.

Implementation (`crates/core/src/format.rs`, `trim_fragment_period`):

- Only a single trailing `.` is considered (closing quotes/brackets/whitespace after it are
  preserved; ellipses are left intact). `?`, `!`, Devanagari danda `।` and internal punctuation
  are never touched.
- Any internal sentence boundary (`. `, `!`, `?`, `।`) means two or more sentences, so the
  text is returned unchanged (current punctuation kept).
- Otherwise word tokens are counted and checked for completeness:
  - 1-3 words: always drop the trailing period (`Haan.` -> `Haan`, `Theek hai.` -> `Theek
    hai`, `Thank you.` -> `Thank you`). Closing quote stays balanced (`"theek hai."` ->
    `"theek hai"`).
  - 4+ words: keep the period only when the single sentence looks complete - it contains a
    Hinglish copula/auxiliary/finite verb (e.g. `hai`, `hain`, `tha`, `chahiye`, `karta`,
    `jayega`, `karo`, `bheja`, `dekha`, ...), an English auxiliary/contraction (`is/will/can/
    let's/doesn't/...`), an English imperative first word (`Open ...`, `Please send ...` -
    `please` is a subject marker), an English subject + lexical verb, or a determiner + linking
    verb (`The report looks good.`). Otherwise the period is dropped (`Kal morning 10 baje
    meeting.`, `Mera naam Pritam Mandal.`, `Mujhe kal office jana.`, `Yeh mera monthly
    report.`). Hinglish infinitives (`jana`, `aana`, `bolna`, ...) are deliberately not
    complete; ambiguous particles/nouns (`ki`, `do`, `na`, `ne`, `se`, `the`) are excluded
    from the verb markers.
- Punctuation off still runs `strip_punctuation` first, unchanged. Capitalisation runs after
  the period decision, so sentence-start capitals are unaffected.
- Heuristic limitation: Hinglish completeness is a lightweight lexicon/morphology heuristic,
  not a parser. A valid 4+ word single sentence lacking every listed verb/aux pattern may lose
  its final period; multi-sentence text and questions/exclamations are never affected.

Validation: 7 format tests (4 new: short fragments, complete sentences, multi-sentence/other
marks, punctuation-off; existing tests updated for the smart period), 95 tests total (74 core +
8 bench + 13 src-tauri); clippy `-D warnings`, fmt and `npm run build` pass. Examples covered:
`Haan.` -> `Haan`; `Theek hai.` -> `Theek hai`; `Kal milte hain.` -> `Kal milte hain`; `Kal
morning 10 baje meeting.` -> `Kal morning 10 baje meeting`; `Mera naam Pritam Mandal.` ->
`Mera naam Pritam Mandal`; `Yeh mera monthly report.` -> `Yeh mera monthly report`; `Kal
morning das baje meeting hai.` unchanged; `Please send me the report.` unchanged; `The report
looks good.` unchanged; `Chalo kal milte hain.` unchanged; `Maine kal email bheja.` unchanged;
`haan. theek hai.` -> `Haan. Theek hai.`; `Theek hai!` and `Kya kar rahe ho?` unchanged.
Default E2E (`Kal morning das baje meeting hai.`) still passes because it is a 5-word sentence
with `hai`.

Shipped in **v0.3.3** (`b9d3aa9`, tag `v0.3.3`): release workflow passed (CI gate, Ubuntu
AppImage/deb/rpm/pacman, Arch `.pkg.tar.zst`, Windows NSIS+MSI, release). Downloaded NSIS
installer hash matches `SHA256SUMS.txt` (`400efc7e...788faa`). Local release build default E2E
PASS (`Kal morning das baje meeting hai.` unchanged).
