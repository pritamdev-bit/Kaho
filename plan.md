# Kaho (कaho) — Hinglish Voice Typing: Revised Project Plan

Tauri v2 + Rust, fully local, Roman-script output

> **Revision 2 — 2026-12-25.** Updated after a primary-source research pass (crate source, upstream repos, official docs, Hugging Face API, NVD). Evidence, citations and open questions live in `research/plan-review.md`. API names and versions below were verified on 2026-12-25 against the pinned versions; re-verify when bumping a dependency.

## 1. Objective and priorities

Build a lightweight, offline-first desktop voice-typing utility. The user holds a global push-to-talk (PTT) hotkey, speaks code-mixed Hindi + English (Hinglish), releases the key, and the text appears at the active cursor in **casual Roman script**.

**Must-haves, in priority order:**

1. **Accuracy** of the recognised words (measured, not assumed).
2. **Hinglish understanding**: English words stay English (`meeting`, not `miting`), Hindi words use natural chat spellings (`hai`, `nahi`, `mein`).
3. **Roman text output** by default (Devanagari optional via a mode switch).

**Constraints**

- **OS priority:** 1. Windows, 2. Linux X11, 3. macOS, 4. Linux Wayland (later, see section 9).
- **Privacy:** 100% local inference. No audio or text ever leaves the machine. The app's only network request is the one-time, hash-verified model download (stated honestly in the docs and UI). After that download the app makes no network requests.
- **Hardware target:** consumer laptop, 16 GB RAM, 4 GB VRAM GPU or a modern CPU.
- **Threat model (explicit):**
  - **In scope:** a tampered or corrupted model file, a network attacker on the model download, a compromised dependency or frontend, accidental injection into the wrong window or an elevated window, clipboard leakage through Windows clipboard history/cloud sync, control-character injection from a transcript, another local process tampering with settings/dictionaries.
  - **Out of scope:** same-user malware, admin/root, a compromised OS or WebView2 runtime, hardware keyloggers. The app raises the bar; it cannot defend against these. Say so in the docs.
  - **Residual risks to document:** swap/hibernation, OS crash dumps, and whisper.cpp's internal state buffers (not zeroed on free).

**Guiding rule:** prove accuracy first, then build the app around it. Every API name in this plan was verified against the pinned version on 2026-12-25; when a dependency is bumped, re-verify against its docs/source before coding against it.

---

## 2. Key design decisions (changed from the first plan)

| Topic | First plan | Revised plan | Why |
| --- | --- | --- | --- |
| Roman conversion | Pure rule-based schwa deletion | Three layers: loanword dictionary, common Hinglish word list, rules as fallback; plus Unicode normalisation and a Latin-token user dictionary | Whisper in Hindi mode usually writes English words in Devanagari (`मीटिंग`). Rules alone would produce `miting`. |
| Accuracy proof | Verified at the end | **Phase 0a** raw ASR matrix, then **Phase 0b/1** converter, both on real recordings before any app code | Find out in a day if the approach works, not after building the UI. Splits the circular dependency in the first revision. |
| STT mode | `hi` or auto-detect only | Benchmark `hi`, `en` with a Roman Hinglish prompt, auto-detect, and Hinglish-tuned models (see Phase 0) | Roman-direct output may be possible and would remove most of the converter risk. |
| Model default | `large-v3-turbo` everywhere | Chosen per hardware after benchmarking; `small`/`medium` q8_0 default on CPU-only | Turbo is fast but can be less accurate on Hindi; `<3s` on CPU is optimistic. |
| Hinglish models | "search Hugging Face" | Concrete candidates: Oriserve `Whisper-Hindi2Hinglish-Apex/Prime/Swift` (Apache-2.0, Roman Hinglish output) and `shunyalabs/zero-stt-hinglish` (OpenRAIL) | They output Roman Hinglish natively and are licensed for use; test GGML conversion in Phase 0. |
| VAD | Energy gate first, VAD later | **Silero VAD from the start** via whisper-rs's built-in VAD (`WhisperVadContext`, `FullParams::enable_vad`); energy gate only as a cheap pre-check | whisper-rs 0.16.0 already exposes it; the model is 864 KB, MIT. VAD is the strongest anti-hallucination lever. |
| Text injection | Clipboard + simulated paste | Direct typing first (`enigo`), clipboard paste as fallback with Windows clipboard-history exclusion and sequence-number check | Avoids fixed delays, terminal paste differences, clipboard history leakage and clobbering non-text clipboard data. |
| Default hotkey | `Ctrl+Space` / `Alt+Space` | `RightCtrl` (single key held) by default; also `RightAlt`, `F8`, `F9`, or `Ctrl+Alt+Space`, rebindable; test AltGr layouts | Holding one key is easier than a three-key chord; `RegisterHotKey` cannot register a modifier alone, so single keys use a 10 ms `GetAsyncKeyState` poll. The first two clash with IME switching, autocomplete and the Windows window menu. AltGr is Ctrl+Alt on some layouts, so keep it rebindable. |
| Code layout | `bench/` reuses modules inside `src-tauri/src` | Cargo workspace: Tauri-free `crates/core`, `crates/bench`, thin `src-tauri` | A binary crate that depends on Tauri cannot be cleanly reused by the bench CLI; core logic must be testable without Tauri. |
| Security | Not covered | Dedicated section with concrete mitigations, threat model and verified platform facts | Model parser, shell-outs, control/bidi characters, UIPI, clipboard, Tauri ACL and CSP are real risks. |
| whisper-rs usage | Not specified | One `WhisperContext` + one reused `WhisperState` on a worker thread; one `FullParams` template cloned per dictation; never `set_abort_callback_safe` | 0.16.0 leaks `FullParams` strings/closures and has a soundness bug in the safe abort callback. |

---

## 3. Tech stack (verified versions, 2026-12-25)

- **App shell:** Tauri v2 — `tauri` 2.13.1, `tauri-build` 2.8.1, `tauri-plugin-global-shortcut` 2.4.1, `tauri-plugin-single-instance` 2.5.5, `tauri-plugin-store` 2.5.1. Add `tauri-plugin-clipboard-manager` 2.5.0 only for the fallback paste path (or use raw Win32 clipboard calls on Windows for exclusion formats). `tauri-plugin-updater` 2.14.1 only if auto-update is added later.
  - Plugins currently require **Rust ≥ 1.94**; pin the toolchain in `rust-toolchain.toml`.
- **Frontend:** minimal HTML/CSS/TypeScript (Vite): a settings window and a small frameless always-on-top recording pill. No remote content, no `withGlobalTauri`.
- **Audio:** `cpal` 0.18.2 for capture (note: `Stream` is `Send + Sync`; `build_input_stream` takes `(config, data_cb, error_cb, timeout)`; `play()` must be called), `rtrb` 0.4.1 or `ringbuf` 0.6.1 for the lock-free capture ring buffer, `rubato` 5.1.1 for resampling to 16 kHz mono `f32` (`Fft`/`FixedSync`/`Resampler`; `process_all` for a recorded clip, `process_into_buffer` for real-time).
- **Speech-to-text:** `whisper-rs` 0.16.0 (`whisper-rs-sys` 0.15.0, which vendors **whisper.cpp 1.8.3**; upstream is 1.9.6 — see section 10 for CVE tracking).
  - Verified Cargo features: `coreml`, `cuda`, `hipblas`, `intel-sycl`, `metal`, `openblas`, `openmp`, `vulkan`, `raw-api`, `log_backend`, `tracing_backend`. There is **no** `accelerate` feature.
  - Prefer **Vulkan** on Windows/Linux, `metal` on macOS, CPU fallback always available. The `vulkan` feature requires `VULKAN_SDK` at build time and links `vulkan-1`/`vulkan`; test runtime fallback on a machine without a Vulkan loader (VM/RDP).
- **Voice activity detection:** Silero VAD via whisper-rs: `WhisperVadContext` (`segments_from_samples`, `detect_speech`, `probabilities`) and `FullParams::{set_vad_model_path, enable_vad, set_vad_params}`. Model `ggml-silero-v6.2.0.bin` (885,098 bytes, MIT) from `ggml-org/whisper-vad`. Defaults: threshold 0.5, min speech 250 ms, min silence 100 ms, speech pad 30 ms, overlap 0.1 s.
- **Text injection:** `enigo` 0.6.1 — `Enigo::new(&Settings::default())`, `Keyboard::text(&mut self, text: &str)`, `Keyboard::key(Key, Direction)`. Default feature is `x11rb`; `wayland`/`libei` features are experimental. Linux Wayland fallback (later): `wtype` with text on **stdin** (`-`), or libei; `ydotool` only with documented risks.
- **Roman conversion:** custom pure-Rust module with three layers (section 6), plus `unicode-normalization` for NFC.
- **Memory/secret hygiene:** `zeroize` 1.9.2 (`Zeroizing<Vec<f32>>`, `Zeroizing<String>`).
- **Model downloader:** `reqwest` 0.13.5 (rustls) or `ureq`, `sha2`, `tempfile` 3.27.0.
- **Quality tooling:** `cargo test --locked`, `cargo clippy -- -D warnings`, `cargo fmt --check`, `cargo audit`, `cargo deny` (optional), committed `Cargo.lock`, `npm ci` with committed lockfile, GitHub Actions pinned by commit SHA.

---

## 4. Directory and module architecture

```text
/
├── Cargo.toml                      # [workspace] members = ["crates/core", "crates/bench", "src-tauri"]
├── rust-toolchain.toml             # pinned toolchain (Rust >= 1.94 for Tauri plugins)
├── crates/
│   ├── core/                       # NO Tauri dependency — pure, fast tests
│   │   ├── Cargo.toml
│   │   ├── data/
│   │   │   ├── loanwords.tsv       # Devanagari -> English (मीटिंग -> meeting), compiled in via include_str!
│   │   │   └── hinglish_words.tsv  # Devanagari -> casual Roman (है -> hai), compiled in via include_str!
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── state.rs            # Pure state machine (Idle/Recording/Transcribing/Injecting/Error/LoadingModel)
│   │       ├── audio.rs            # cpal capture, bounded ring buffer, mono + 16 kHz resample, RMS levels
│   │       ├── vad.rs              # Silero VAD wrapper, energy pre-check, hallucination guard
│   │       ├── stt.rs              # whisper-rs context/state lifecycle, FullParams template, inference
│   │       ├── transliterate/
│   │       │   ├── mod.rs          # Pipeline: normalise -> tokenise -> dictionaries -> rules -> cleanup
│   │       │   ├── dictionary.rs   # Layers 1 and 2 (loanwords + common words + user dict, incl. Latin tokens)
│   │       │   ├── rules.rs        # Layer 3: consonants, matras, schwa deletion
│   │       │   └── tests.rs        # Realistic Whisper-output test cases + golden convention pairs
│   │       ├── sanitize.rs         # Character allow-list policy, length cap, property tests
│   │       ├── models.rs           # Manifest (URL, size, SHA-256, licence), verified downloader, load-time check
│   │       └── history.rs          # Last-dictation buffer for undo (memory only by default), zeroized
│   └── bench/                      # Phase 0 accuracy lab (CLI), depends only on core
│       ├── Cargo.toml
│       ├── recordings/             # ~30-100 WAVs of your own voice (git-ignored if private)
│       ├── references.tsv          # file, ideal Roman Hinglish text, category
│       └── report/                 # WER/CER/latency/RAM results per model + setting
├── src-tauri/                      # thin Tauri shell
│   ├── Cargo.toml
│   ├── build.rs                    # tauri_build::Attributes::new().app_manifest(AppManifest::new().commands(&[...]))
│   ├── tauri.conf.json             # CSP, windows, bundle, Info.plist reference
│   ├── Info.plist                  # macOS: NSMicrophoneUsageDescription, LSUIElement
│   ├── capabilities/               # Per-window permissions: settings.json, pill.json (pill: almost nothing)
│   ├── data/                       # seed data only if not embedded; user_dictionary.json lives in app data dir at runtime
│   └── src/
│       ├── main.rs
│       ├── lib.rs                  # Builder, single-instance (first), tray, hotkey registration, quit path
│       ├── commands.rs             # IPC commands, argument validation, window-label checks
│       ├── injector.rs             # Direct typing, clipboard fallback (Win32 exclusion + sequence check), modifier wait
│       ├── foreground.rs           # Foreground window identity, integrity level, blocklist/overrides
│       └── settings.rs             # Validated settings load/save, size limits
├── research/plan-review.md         # Evidence and citations for this revision
└── plan.md
```

**Rules**

- `crates/core` must not depend on `tauri`, `enigo`, or any windowing crate. The bench CLI and the app share exactly the same capture/VAD/STT/converter/sanitiser code path.
- Seed dictionaries are compiled in (`include_str!`); the runtime `user_dictionary.json` lives under the per-user app data directory, never in the install directory.
- `injector.rs` stays in `src-tauri` (platform APIs), but its policy (sanitise, modifier wait, per-app choice) is unit-testable.

---

## 5. Phase 0: Accuracy lab (do this first, before any Tauri code)

**Goal:** decide the STT configuration and the converter design from measured results on your own voice.

### 5.1 Phase 0a — raw ASR matrix

1. Build `crates/bench` (depends only on `crates/core`): takes a WAV file, runs Whisper only, prints raw output, script mix (Devanagari vs Latin vs mixed), timing, and peak memory.
2. Record **at least 100 real phrases** (50 is the absolute minimum; report bootstrap 95% confidence intervals if you stop at 50), in your normal speaking style, covering: short commands, long sentences, English-heavy sentences, Hindi-heavy sentences, numbers and times, names, technical jargon (`pull request`, `deploy`, `API`), background noise, and silent/near-silent clips. **Also record silence/noise clips with the initial prompt active** to measure prompt leakage.
3. Write the ideal Roman Hinglish text for each in `references.tsv`, in the spelling style you actually type, with a category column. Keep a dev/test split; touch the test split once.
4. Run the matrix below and record WER and CER (raw and normalised), latency (p50/p95), real-time factor, peak RSS/VRAM, model load time, silence hallucination rate, prompt-leak rate, and script mix of raw output.

| Variable | Options to test |
| --- | --- |
| Model (official GGML, exact files) | `ggml-large-v3-turbo-q8_0.bin` (874 MB), `ggml-large-v3-turbo-q5_0.bin` (574 MB), `ggml-large-v3-q5_0.bin` (1.08 GB), `ggml-medium-q8_0.bin` (823 MB), `ggml-small-q8_0.bin` (264 MB), `ggml-base-q8_0.bin` (78 MB). Note: there is **no** `large-v3-q8_0` in the official repo. |
| Hinglish-tuned models | Oriserve `Whisper-Hindi2Hinglish-Apex` (base `large-v3-turbo`, Apache-2.0), `Prime` (base `large-v3`, Apache-2.0), `Swift` (base `whisper-base`, Apache-2.0) — all output Roman Hinglish and are in Transformers format; test conversion with whisper.cpp's `convert-h5-to-ggml.py`. Also `shunyalabs/zero-stt-hinglish` (base `whisper-medium`, OpenRAIL, mixed-script). AI4Bharat IndicWhisper (MIT, Devanagari, not distributed as GGML) is a reference point only. |
| Language setting | `hi`, `en` with a Roman Hinglish initial prompt, auto-detect |
| Prompt | none vs. a Roman Hinglish prompt vs. a Devanagari-plus-English prompt; test prompt leakage on silence/noise |
| Decoding | Greedy vs. a small beam size; temperature fallback on/off; `suppress_nst` on/off; `audio_ctx` default vs. reduced for short clips; flash attention on/off |
| VAD | off vs. Silero VAD on (whisper.cpp `--vad` / whisper-rs `WhisperVadContext`) |

5. Inspect **what Whisper actually outputs** for English words in each mode (Devanagari transliteration, Roman, or a mix). This decides how much work the converter needs.

**Reference numbers (Whisper paper, Devanagari references, for context only):** Common Voice 9 Hindi WER — tiny 108.3, base 106.5, small 43.6, medium 31.5, large 25.0, large-v2 21.9; FLEURS Hindi — tiny 102.3, base 101.1, small 38.4, medium 26.8, large 26.9, large-v2 21.5. `large-v3`/`turbo` are not in the paper; benchmark them yourself. Vendor-reported Hinglish WER for Oriserve (FLEURS / Common Voice 20 / Indic-Voices): Apex 29.79 / 35.96 / 47.64; Prime 28.68 / 32.43 / 60.82; Swift 35.09 / 38.65 / 65.21 — shortlist signal only, not proof.

### 5.2 Phase 0b — converter evaluation

After Phase 0a decides the script situation, build the converter (Phase 1) against the *observed* raw outputs, then re-run the same recordings end-to-end and record final WER/CER. Keep the Phase 0a raw outputs as fixtures for `transliterate/tests.rs`.

### 5.3 Decision gate — recorded 2026-12-26

**Test set:** 41 self-recorded phrases (9 categories: short, long, english_heavy, hindi_heavy, numbers, names, jargon, noise, silence), 16 kHz mono WAV, 6 s each (long = 12 s). Full data: `crates/bench/report/phase0a/`, `phase0a-extra/`, `phase0a-converted/`, `phase0a-extra-converted/`; analysis: `research/phase0a-results.md`.

**Raw ASR matrix (Vulkan, RTX 2050, threads 8, flash-attn, VAD on, greedy, suppress_nst on):**

| Config | WER | CER | p50 ms | p95 ms | RTF | Peak MB | Silence hall. | Devanagari chars |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| small-q8_0 · hi · none | 103.9% | 101.1% | 282 | 4911 | 0.22 | 390 | 0/3 | 85% |
| small-q8_0 · hi · roman prompt | 83.1% | 74.2% | 220 | 2956 | 0.13 | 401 | 0/3 | 52% |
| small-q8_0 · en · none | 79.6% | 59.0% | 148 | 225 | 0.03 | 401 | 0/3 | 0% |
| small-q8_0 · en · roman prompt | 49.8% | 30.6% | 163 | 297 | 0.04 | 401 | 0/3 | 0% |
| large-v3-turbo-q8_0 · hi · none | 84.9% | 80.6% | 493 | 714 | 0.09 | 950 | 0/3 | 80% |
| large-v3-turbo-q8_0 · hi · roman prompt | 65.7% | 53.3% | 424 | 639 | 0.08 | 951 | 0/3 | 42% |
| large-v3-turbo-q8_0 · en · none | 69.3% | 51.3% | 404 | 550 | 0.08 | 951 | 0/3 | 0% |
| large-v3-turbo-q8_0 · en · roman prompt | 59.4% | 37.6% | 405 | 670 | 0.08 | 952 | 0/3 | 0% |

**Converter applied to `hi`-mode hypotheses (`eval-converter`):**

| Config | Orig WER | Conv WER | Orig CER | Conv CER |
| --- | ---: | ---: | ---: | ---: |
| small-q8_0 · hi · none | 103.9% | 75.7% | 101.1% | 52.1% |
| small-q8_0 · hi · roman | 83.1% | 64.0% | 74.2% | 42.2% |
| large-v3-turbo-q8_0 · hi · none | 84.9% | **31.4%** | 80.6% | **19.7%** |
| large-v3-turbo-q8_0 · hi · roman | 65.7% | 34.1% | 53.3% | 21.5% |

**Extra models (`hi`, no prompt, converter):** `medium-q8_0` 39.7% WER / 25.3% CER (p50 673 ms, 937 MB); `large-v3-turbo-q5_0` 33.6% / 20.2% (p50 547 ms, 937 MB); `large-v3-q5_0` **29.0% / 19.6%** (p50 1647 ms, 1198 MB). CPU-only spot check (5.3 s clip, VAD on, threads 8): `small-q8_0` 3.0 s (RTF 0.57, 480 MB); `medium-q8_0` 8.4 s (RTF 1.58, 1154 MB).

**Decision:**

- **`hi` mode + the three-layer converter is the chosen path.** `en` mode is rejected as the default: it translates pure-Hindi sentences into English (e.g. "agar aap chahein to main aaj shaam tak yeh report complete karke aapko email kar sakta hoon…" → "If you want, I can complete this report and email you.") and turbo sometimes emits mixed Devanagari even in `en` mode. `hi` mode transcribes accurately in Devanagari (English words stay in Latin) and the converter turns it into Roman Hinglish.
- **Default (GPU, 4 GB VRAM):** `ggml-large-v3-turbo-q8_0.bin`, language `hi`, no initial prompt, greedy, `suppress_nst=true`, `no_context=true`, VAD on (standalone Silero gate + built-in filter), `flash_attn=true`, threads 8, + converter. **31.4% WER / 19.7% CER**, p50 ~0.49 s, ~950 MB RSS, 0/3 silence hallucinations.
- **Quality mode:** `ggml-large-v3-q5_0.bin` + converter: 29.0% WER / 19.6% CER, p50 ~1.65 s, ~1.2 GB RSS.
- **CPU-only:** `medium-q8_0` + converter (39.7% WER / 25.3% CER; ~8.4 s for a 5.3 s clip with VAD) when latency is acceptable; otherwise `small-q8_0` + `en` + Roman prompt (49.8% WER / 30.6% CER) is the better small-model fallback. `small-q8_0` + `hi` + converter is poor (75.7% WER).
- **Targets:** keep WER ≤ 35% and CER ≤ 25% on this test set as the regression bar; silence hallucination rate 0; p50 latency ≤ 1 s on the 4 GB GPU class.
- **Recorded run details:** whisper.cpp 1.8.3 (whisper-rs 0.16.0), Vulkan backend, RTX 2050 4 GB, 8 threads, flash-attn on, greedy, `temperature_inc=0.2`, `audio_ctx=0`, VAD on. Model SHA-256s are pinned in `crates/core/src/models.rs` (`large-v3-turbo-q8_0`: `317eb69c…59a1`, `large-v3-q5_0`: `d75795ec…8ad1`, `medium-q8_0`: `42a1ffcb…6502`, `small-q8_0`: `49c8fb02…779f`).
- **Caveats:** the seed dictionaries were expanded from observed outputs (83 loanword variants + 2 common words), so these numbers are slightly optimistic; build a held-out set before release. Remaining errors are mostly ASR misrecognitions (names, numbers, noise), phonetic loanword variants, and short utterances; names belong in the user dictionary. The `en`-mode translation behaviour and the `hi`-mode Devanagari output are documented in `research/phase0a-results.md`.

**Update — 2026-12-26 (real-use bug report: English words):** In real dictation, `large-v3-turbo-q8_0 · hi` transcribes English words phonetically in Devanagari (e.g. "sometimes it's working" → `सम्टाइम इस वोर्टिं`), which the dictionary converter cannot reliably restore ("samtaaim is vortin"). The Hinglish fine-tune `Oriserve/Whisper-Hindi2Hinglish-Apex` (GGML q8_0 conversion by Marquestra, Apache-2.0, SHA-256 `bef6d9d5…0d4c`, 874 MB) outputs Roman Hinglish directly. On the same 41-phrase set (`apex-hinglish-q8_0 · hi · none`, no prompt, VAD on): **27.5% WER / 18.2% CER**, p50 414 ms, p95 520 ms, 941 MB RSS, 0/3 silence hallucinations, 0% Devanagari. Per-category WER: short 10.0%, names 19.0%, long 22.6%, english_heavy 29.8%, hindi_heavy 32.6%, numbers 34.6%, jargon 37.0%, noise 66.7%. English words are spelled correctly ("Sometimes it's working, sometimes it's not.", "Please make sure ki deployment ke baad logs aur …"). `auto` language is similar (27.6% WER) but slower (p50 770 ms) and slightly worse on Hindi-heavy; `hi` stays the default. **New default model: `apex-hinglish-q8_0`**; `large-v3-turbo-q8_0` + converter remains available as a fallback. Full data: `crates/bench/report/phase0a-apex/`.

**Exit criteria:** met — documented table of results, chosen model and settings, and seed `loanwords.tsv` / `hinglish_words.tsv` built from real Whisper outputs in the recordings.

---

## 6. Phase 1: Roman Hinglish converter (`crates/core/src/transliterate/`)

Build this next because it is pure Rust, fast to test, and central to your requirements.

**Pipeline**

1. **Normalise** each token to NFC (`unicode-normalization`), strip ZWJ/ZWNJ (U+200C/U+200D) before dictionary lookup, and handle decomposed nukta sequences (`क` + `़` vs `क़`).
2. **Tokenise** the text into Devanagari words, non-Devanagari tokens, numbers and punctuation.
3. **Pass through** anything outside `U+0900..=U+097F` unchanged (English words, digits, punctuation, URLs), except for the punctuation/digit normalisation below.
4. For each Devanagari word, apply layers in order:
   - **Layer 1: English loanword dictionary** (`मीटिंग` -> `meeting`, `ईमेल` -> `email`, `प्रोजेक्ट` -> `project`, `डिप्लॉय` -> `deploy`). Seed it from the Phase 0 outputs and common office/tech vocabulary; keep it as a plain data file so it is easy to grow.
   - **Layer 2: common Hinglish word list** (`है` -> `hai`, `नहीं` -> `nahi`, `में` -> `mein`, `कल` -> `kal`, `बजे` -> `baje`, `क्या` -> `kya`) so spellings match how people really type. Include common inflections.
   - **Layer 3: rule-based transliteration** for unknown words only:
     - Casual phonetic mapping, not academic IAST: `क्ष -> ksh`, `ज्ञ -> gya`, `श/ष -> sh`, `च -> ch`, `छ -> chh`, `ड़ -> d/r` (choose one convention and document it), `फ़ -> f`, `ं -> n/m` depending on the following consonant, nukta and chandrabindu handling.
     - **Schwa deletion:** drop the final inherent `a` (`कमल -> kamal`, `नाम -> naam`) and apply medial schwa deletion in standard patterns (`लड़का -> ladka`, `समझ -> samajh`). Expect exceptions (names, Sanskrit-origin words); handle them by adding to the dictionary rather than complicating the rules.
5. **User dictionary** (names, jargon, brand terms) is checked before the other layers and is editable in settings. Apply it to **both Devanagari and Latin tokens** (e.g. `miting -> meeting`) with whole-word, case-insensitive matching. Validate entries on load: reject control characters, newlines, bidi controls, over-long entries; cap file size and entry count.
   - **Word bank (implemented, post-processing):** Settings → Word bank stores `wrong -> correct` pairs (single words or phrases) applied to the final Roman text after conversion and sanitisation. Whole-word, case-insensitive, longest phrase first, no chaining; an empty replacement deletes the matched words. This complements the converter's user dictionary and works with both the Apex model and the turbo+converter fallback.
6. **Cleanup:**
   - Normalise whitespace; capitalisation is a **setting** (off by default for casual chat style, on for formal mode); optional light punctuation handling.
   - Map Devanagari danda `।` (U+0964) to `.` or drop it per the punctuation setting; map Devanagari digits `०-९` to `0-9`; map typographic quotes/dashes to ASCII for typing compatibility.
7. Output mode switch: **Roman** (default) / **Devanagari** (skip conversion) / **Raw** (for debugging).

**Tests (required, in `tests.rs`)**

- Use **realistic Whisper output**, not idealised input. Example pair: `कल मॉर्निंग 10 बजे मीटिंग है` -> `kal morning 10 baje meeting hai`.
- Golden convention pairs: `लड़का -> ladka`, `कमल -> kamal`, `नाम -> naam`, `समझ -> samajh`, `में -> mein`, `नहीं -> nahi`, `क्या -> kya`.
- Also cover: mixed Devanagari/Latin sentences, English passthrough untouched, numbers and times, punctuation (danda, curly quotes), Devanagari digits, ZWJ/ZWNJ and nukta variants, empty input, input with only English, unknown-word fallback, user-dictionary override (Devanagari and Latin), and one regression test per bug found.
- Keep the Phase 0 references as an end-to-end regression set.

**Data licensing:** record the licence of any external dictionary source. Dakshina (romanisation lexicon, 12 South Asian languages) is CC BY-SA 4.0 (share-alike); Oriserve models are Apache-2.0; AI4Bharat Vistaar/IndicWhisper is MIT.

**Exit criteria:** `cargo test -p hinglish-core` passes; every Phase 0 transcript converts to the agreed reference spelling for the common words.

---

## 7. Phase 2: Core audio and STT engine (no UI yet)

### 7.1 Audio capture (`audio.rs`)

1. Open the default input device with `cpal` 0.18.2 (with a settings option to choose another device). `default_input_device()` returns `Option`; handle `None` with a clear error. Store the device id/description (`DeviceId`, `DeviceDescription`) rather than only a display name.
2. **Real-time callback rules:** the data callback runs on a dedicated high-priority audio thread. Do **not** allocate, lock a `Mutex<Vec>`, log, resample, or emit Tauri events inside it. Push samples into a pre-allocated bounded SPSC ring buffer (`rtrb`/`ringbuf`) or copy into a pre-allocated buffer guarded only by atomics.
3. **Cap the raw buffer at the device rate:** `max_secs × device_rate × channels`. 60 s at 48 kHz stereo f32 is 23.04 MB; 120 s is 46.08 MB. Enforce the cap inside the callback so a missed release event cannot grow memory.
4. Handle sample formats explicitly: `SampleFormat` is `#[non_exhaustive]` and includes `I8/I16/I24/I32/I64/U8/U16/U24/U32/U64/F32/F64` and DSD variants. Support at least `I16`, `I32`, `F32` (and `U16`/`I24` if cheap); reject DSD with a clear error.
5. Call `play()` after building the stream (streams start stopped). `pause()` may return `UnsupportedOperation`; do not depend on it. Handle `ErrorKind::{DeviceChanged, DeviceNotAvailable, DeviceBusy, PermissionDenied, StreamInvalidated, HostUnavailable}` in the error callback and rebuild the stream.
6. **Resample on the worker thread**, not in the callback: downmix to mono, then resample to **16 kHz** with `rubato` 5.1.1 (`Fft` + `FixedSync` + `Resampler::process_all` for the recorded clip; `process_into_buffer` if streaming). Skip resampling if the device is already 16 kHz mono.
7. Emit RMS levels about every 50 ms (20 Hz) for the pill, computed on the worker thread; stop emitting when the pill is hidden.
8. Keep audio **in memory only**. Wrap raw, mono and 16 kHz buffers in `Zeroizing<Vec<f32>>` and drop/zeroize after transcription.
9. Enforce a **maximum recording length** (default 60 s, configurable) and a **trailing hangover** of ~200–300 ms after the PTT release event so the last word is not clipped; let VAD trim.

### 7.2 Speech gate and anti-hallucination (`vad.rs`)

1. **Silero VAD gate first**, using the standalone `WhisperVadContext::segments_from_samples` (whisper-rs 0.16.0) before calling `WhisperState::full`. If the VAD returns **0 speech segments**, reject the recording and inject nothing without decoding. Defaults: threshold 0.5, min speech 250 ms, min silence 100 ms, speech pad 30 ms, overlap 0.1 s. Use an energy gate only as a cheap pre-check before VAD.
   - **Verified pitfall:** whisper.cpp 1.8.3's built-in VAD (`FullParams::enable_vad` + `set_vad_model_path`) only filters speech segments for decoding; when it finds no speech it still decodes the original audio and can hallucinate. A 2 s near-silent recording produced a multilingual hallucination in 51.7 s with built-in VAD alone; the standalone gate rejected it in 56 ms with empty output. Keep `enable_vad(true)` as a second filter for speech recordings, but the standalone gate is what guarantees "silence injects nothing".
2. Reject recordings under a minimum length **and** recordings with no detected speech. Trim leading/trailing silence before inference.
3. **Hallucination filter (layered):**
   - VAD says no speech → inject nothing.
   - Pin the language (`set_language(Some("hi"))` or the chosen mode; never `None`/`"auto"` for dictation) — whisper.cpp documents that auto-detection on non-speech can pick a random language.
   - `set_suppress_nst(true)` (suppress non-speech tokens).
   - Tune decoder-fail thresholds: `set_entropy_thold`, `set_logprob_thold`, `set_no_speech_thold`; consider disabling temperature fallback (`set_temperature_inc(0.0)`) — whisper.cpp notes fallback "tends to turn uncertainty into fluent hallucinations".
   - Reject segments with high `no_speech_probability()` or low token probabilities (`WhisperSegment::no_speech_probability()`, `WhisperToken::token_probability()`).
   - Finally, a known-phrase list (e.g. "Thank you for watching") maintained from Phase 0 observations.
4. Test the filter on silence, noise, music, and **silence/noise with the initial prompt active**.

### 7.3 Whisper runner (`stt.rs`, `models.rs`)

1. Models live in `<app_data_dir>/models/`. Default and alternatives come from the Phase 0 decision gate.
2. **Lifecycle:** one `WhisperContext` + one reused `WhisperState` on a dedicated worker thread, fed by a bounded channel of capacity 1 (drop/ignore new presses while busy). `WhisperContext::new_with_params` loads the model without state; `create_state()` allocates KV caches/decoder buffers once; `WhisperState::full` clears results and reuses state buffers on later calls. Never create a state per dictation.
3. **`FullParams` template:** build one `FullParams` at startup and `clone()` it per dictation. In whisper-rs 0.16.0, `FullParams` has no `Drop`, so `set_language(Some(..))`, `set_initial_prompt`, `set_vad_model_path(Some(..))` and the three `*_callback_safe` setters leak memory on every call. **Do not call `set_abort_callback_safe`** — it has a type-confused trampoline (undefined behaviour). If you need a deadline/cancel, use a raw `set_abort_callback` with your own `catch_unwind`-protected trampoline.
4. **Defaults to override** (whisper.cpp 1.8.3): `print_progress = true`, `print_timestamps = true`, `language = "en"`, `suppress_nst = false`, `n_threads = min(4, hardware_concurrency)`, `temperature = 0.0`, `temperature_inc = 0.2`, `entropy_thold = 2.4`, `logprob_thold = -1.0`, `no_speech_thold = 0.6`, `greedy.best_of = 5`, `beam_size = -1`, `audio_ctx = 0`. `no_context` already defaults to `true`. Set print flags false, set language explicitly, set `suppress_nst(true)`.
5. **Flash attention:** `WhisperContextParameters::flash_attn` defaults to **false** in whisper-rs (the whisper.cpp CLI defaults to true). Benchmark both; it affects memory and speed.
6. **Warm-up:** run one inference on ~1 s of silence at startup (discard output) to allocate compute buffers and warm GPU shaders; expose a `WarmingUp`/`LoadingModel` state.
7. **Model switch:** drop the old `WhisperState`, then the old `WhisperContext`, before loading the new model; otherwise peak memory is old + new. Block dictation or show "Loading model".
8. **GPU:** enable `vulkan` (Windows/Linux) or `metal` (macOS) via Cargo features; verify runtime fallback to CPU on machines without a Vulkan loader/GPU. `use_gpu` defaults to true when a GPU feature is compiled in; `gpu_device` defaults to 0.
9. **Model downloader** (security requirements in section 10): a checked-in manifest per model (file name, byte size, SHA-256, fixed HTTPS URL, licence). whisper.cpp's models README publishes only **SHA-1** hashes, so compute and pin your own SHA-256. Download to a temp file created in the destination directory (`tempfile`/`create_new`), enforce a maximum size, follow only HTTPS, verify SHA-256, then atomically rename. Verify the hash again before loading. Never load an unverified file; never load user-supplied model files in-process (see section 10).

### 7.4 Memory budget and lifecycle

**Model weights (HF `ggerganov/whisper.cpp`):** `large-v3-turbo-q8_0` 874 MB, `large-v3-turbo-q5_0` 574 MB, `large-v3-turbo` f16 1.62 GB, `large-v3-q5_0` 1.08 GB, `large-v3` f16 3.10 GB, `medium-q8_0` 823 MB, `medium` f16 1.53 GB, `small-q8_0` 264 MB, `small` f16 488 MB, `base-q8_0` 78 MB, `tiny-q8_0` 41.5 MB.

**whisper.cpp README runtime memory (f16):** tiny ~273 MB, base ~388 MB, small ~852 MB, medium ~2.1 GB, large ~3.9 GB. The gap is the `whisper_state` (KV caches, logits, decoder and compute buffers). Quantisation shrinks weights but not state buffers proportionally. **Estimates to verify in Phase 0:** `small-q8_0` ~0.7–0.9 GB, `medium-q8_0` ~1.6–1.9 GB, `large-v3-turbo-q8_0` ~2.0–2.5 GB, `large-v3-turbo` f16 ~2.8–3.3 GB. On a 4 GB VRAM GPU, f16 turbo/large plus compute buffers may exceed 4 GB; benchmark q8_0/q5_0 or small/medium and record peak VRAM.

**Rules:** pre-allocate capture buffers; zeroize with `Zeroizing<Vec<f32>>`/`Zeroizing<String>`; drop state before context on switch/quit; never log transcripts/audio/prompts; bounded worker queue of 1; emit events only to the pill. `whisper_free_state`/`whisper_free` free without zeroing, and segment text lives in state buffers until the next `full()` or state drop — treat as residual risk.

**Exit criteria:** the CLI-equivalent pipeline runs from a live microphone in a test binary: record, gate, transcribe, convert, print — with peak RSS/VRAM recorded.

---

## 8. Phase 3: Tauri shell, hotkey and state machine

1. Initialise a Tauri v2 project (`npm create tauri-app@latest`, Vanilla TypeScript) and restructure into the workspace (section 4).
2. Add **`tauri-plugin-single-instance` first** (plugins run in registration order). Its callback receives `argv`/`cwd` from the second instance — use it only to show the settings window; do not log or act on the arguments.
3. **App command ACL:** in `build.rs`, declare every app command with `tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&[...]))`. Without this, **all app commands are callable from every window by default** — the pill would be able to call settings/model commands. Then grant commands per window in `capabilities/` (pill gets almost nothing; plugin defaults: `global-shortcut` and `clipboard-manager` are empty, `store` allows everything — do not grant store to the pill). Also check the calling window label inside sensitive commands.
4. `tauri.conf.json`:
   - System tray with `Settings`, `Model Manager`, `Quit`. Requires the `tray-icon` Cargo feature on `tauri`; Linux uses the `libappindicator` feature of `tray-icon`; tray click events are unsupported on Linux (menu still works).
   - Main `settings` window hides on close instead of exiting (intercept `CloseRequested`, prevent close, hide).
   - A second `pill` window: frameless, transparent, always-on-top, skip-taskbar, about `180x44`, hidden by default. Verified Windows fields: `focus: false`, `focusable: false`, `visible: false`, `alwaysOnTop: true`, `skipTaskbar: true`, `decorations: false`, `transparent: true`, `shadow: false`, `resizable: false`. In tao, `focusable: false` sets `WS_EX_NOACTIVATE`, `focus: false` makes `show()` use `SW_SHOWNOACTIVATE`, and `set_ignore_cursor_events(true)` sets `WS_EX_TRANSPARENT | WS_EX_LAYERED`. `visibleOnAllWorkspaces` is unsupported on Windows. `macOSPrivateApi` is a no-op since Tauri 2.12.1.
   - **Pill placement:** use `app.cursor_position()` + `app.monitor_from_point(x, y)` (or the foreground window's monitor) and position within `Monitor::work_area()` so the pill sits above the taskbar and respects DPI — not "bottom of the primary monitor".
   - **CSP:** `default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src ipc: http://ipc.localhost; object-src 'none'; base-uri 'none'; frame-src 'none'` (adjust for Vite via `devCsp`). Tauri injects nonces/hashes into `script-src`/`style-src` when `dangerousDisableAssetCspModification` is false (default). Never allow `data:`/`blob:` in `script-src`. Consider `freezePrototype: true` (test your frontend first) and the `isolation` pattern for high-assurance IPC validation. No remote content, no `withGlobalTauri`, devtools off in release.
5. **State machine** in `crates/core/src/state.rs`: `LoadingModel/WarmingUp -> Idle -> Recording -> Transcribing -> Injecting -> Idle`, plus `Error`. Pure enum + transition table with tests.
   - Ignore repeated `Pressed` events while already recording (global-hotkey uses `MOD_NOREPEAT` by default, but still guard).
   - Ignore new presses while transcribing or injecting (or queue one, decide and document — recommended: ignore).
   - Always return to `Idle` after errors via an RAII guard; wrap the worker in `catch_unwind`; show a short error in the pill.
6. **Hotkey:** combos are registered via `tauri-plugin-global-shortcut` from Rust only (no frontend permission needed); single-key bindings (`RightCtrl`, `RightAlt`, `F8`, `F9`) are watched by a 10 ms `GetAsyncKeyState` polling thread because `RegisterHotKey` cannot register a modifier key on its own. Default `RightCtrl`; fully rebindable, with conflict feedback if combo registration fails. Test on an AltGr layout (AltGr is Ctrl+Alt on some layouts).
   - `Pressed`: show pill, start capture. `Released`: stop capture, run gate, STT, convert, sanitise, inject, hide pill.
   - **The handler runs synchronously on the emitting thread** (Windows message-loop thread / macOS main thread / X11 hotkey thread). It must only update state and send to the worker channel; never resample or run inference there.
   - **Release detection:** verified on all three targets — Windows uses `RegisterHotKey` + `MOD_NOREPEAT` and a 10 ms timer polling `GetAsyncKeyState`; macOS uses Carbon `kEventHotKeyPressed/Released`; X11 uses `XGrabKey` with XKB detectable auto-repeat and `KeyRelease`. Release latency on Windows is up to ~10 ms plus message-loop delay; if the message loop is blocked, release detection stalls.
   - **Cancel key:** do not register bare `Esc` globally (it steals Esc from the foreground app). Use a chord such as `Ctrl+Alt+Esc`, register it only while recording/transcribing, and unregister in a `Drop` guard on every path.
7. Optional toggle mode (press once to start, again to stop) as an accessibility alternative.
8. **Quit path:** on tray Quit / exit — unregister shortcuts, stop and drop the capture stream, signal cancel, join the worker, zeroize buffers/history, drop state then context. Add an `Exiting` guard so nothing injects after quit starts.

---

## 9. Phase 4: Text injection (`injector.rs`)

**Simplest working solution first: type the text directly.**

1. **Sanitise** (`sanitize.rs`) before any injection. This is load-bearing: `enigo` 0.6.1 on Windows maps `\n` → **Return** and `\t` → **Tab**, skips `\r`, and errors on `\0`; macOS `fast_text` handles newlines/tabs specially. Policy:
   - Normalise to NFC.
   - Replace `\n`, `\r`, `\t`, U+2028, U+2029 and other whitespace runs with a single space.
   - Drop all C0/C1 controls, DEL, bidi controls (U+202A–U+202E, U+2066–U+2069, U+200E/U+200F, U+061C), zero-width characters (U+200B–U+200D, U+FEFF), BOM, and other Unicode format characters (`Cf`).
   - Map typographic quotes/dashes to ASCII if the typing path is layout-sensitive.
   - Collapse whitespace, trim, cap length (e.g. 2,000–5,000 chars or derived from max recording length).
   - Property-test: for arbitrary input, output contains no character outside the allowed set and `enigo.text()` can never see `\n`, `\r`, `\t`, `\0`.
2. **Wait for modifiers to be released.** After the PTT key is released, the user's Ctrl/Alt may still be physically down. Poll modifier state (`GetAsyncKeyState` on Windows; platform equivalent elsewhere) or wait a short bounded time before typing or pasting so the app does not send `Ctrl+Alt+V` or similar.
3. **Primary method:** `enigo` 0.6.1 — `Enigo::new(&Settings::default())`, `Keyboard::text(&mut self, text: &str)`, `Keyboard::key(Key, Direction)`. Test long strings and non-ASCII punctuation. On X11 there is no fast-text path: `text()` falls back to per-character `Key::Unicode` with temporary keymap remapping (slower; test Devanagari mode).
4. **UIPI pre-check (Windows):** `SendInput` fails when blocked by UIPI, and Microsoft states "neither `GetLastError` nor the return value will indicate the failure was caused by UIPI blocking." `enigo` returns an error when `SendInput` inserts fewer events than requested, but cannot tell you it was UIPI. Before injecting, read the foreground window's process integrity level (`GetForegroundWindow` → `GetWindowThreadProcessId` → `OpenProcessToken` → `GetTokenInformation(TokenIntegrityLevel)`) and compare with the current process; if the target is higher, show "Cannot type into an elevated window" and skip injection.
5. **Fallback method:** clipboard paste, used only for apps where direct typing fails.
   - **Windows exclusion formats:** set `ExcludeClipboardContentFromMonitorProcessing` (any data in this format), `CanIncludeInClipboardHistory` = DWORD 0, and `CanUploadToCloudClipboard` = DWORD 0 alongside `CF_UNICODETEXT`, so the dictated text does not enter clipboard history or cloud sync. The Tauri clipboard plugin/arboard has no API for this — use raw Win32 clipboard calls.
   - **Sequence-number check:** record `GetClipboardSequenceNumber()` before writing; restore the previous text only if the sequence number is unchanged (the user may have copied something during the delay). Never restore non-text clipboard data with a text-only backup; detect non-text content (image/file list) and warn.
   - Make delays configurable rather than fixed (slow apps and remote desktops need more).
   - Document that third-party clipboard managers may still capture the text.
6. **Per-app override list** in settings to choose "type" or "paste" for specific apps, and a **blocklist** (password managers, banking apps). Resolve the foreground process (Windows: `GetForegroundWindow` → `GetWindowThreadProcessId` → `QueryFullProcessImageNameW`; macOS: frontmost app; X11: `_NET_ACTIVE_WINDOW`/`_NET_WM_PID`) before injecting.
7. **Platform notes**
   - **Windows:** primary target. Test in Notepad, VS Code, Chrome, Word, Windows Terminal, and an elevated (admin) window.
   - **Linux X11:** `enigo` direct typing (default `x11rb` feature).
   - **Linux Wayland:** global shortcut plugins generally do not work on Wayland because of the protocol's security model. Treat Wayland as a later milestone. Options: the `org.freedesktop.portal.GlobalShortcuts` portal (v2 has `Activated`/`Deactivated` signals; GNOME 48+ via `xdg-desktop-portal-gnome` 48, KDE, Hyprland with manual binding; wlroots/COSMIC backends do not list it) or a compositor-specific shortcut calling a CLI flag. Injection: `wtype` with text on **stdin** (`wtype -`), which avoids leaking the transcript through argv/`/proc/<pid>/cmdline`; `wtype` needs the `virtual-keyboard-unstable-v1` protocol (wlroots, not GNOME/KDE). `ydotool` needs `ydotoold` with `/dev/uinput` access (usually root), takes text as argv (leaks via process list), and is AGPLv3 — document the risks if offered.
   - **macOS:** needs **Accessibility** (for injection; `enigo` checks `AXIsProcessTrustedWithOptions` and prompts by default) and **Microphone** permissions. Add `NSMicrophoneUsageDescription` and `LSUIElement` to `src-tauri/Info.plist` (or `bundle.macOS.infoPlist`). Document that Accessibility permission is broad (keylogging/control).
8. **Undo last dictation:** a second shortcut that sends enough Backspaces to remove the last injected text. Store not just the length but the foreground window identity (process id / window handle) and timestamp at injection; only send Backspaces if the same window is still foreground and the timestamp is recent; otherwise show "cannot undo safely". Zeroize and clear the history entry after undo, on focus change, and on quit.

---

## 10. Security requirements (build these in, not at the end)

**Threat model:** in scope — tampered/corrupted model file, network attacker on download, compromised dependency/frontend, wrong-window or elevated-window injection, clipboard history/cloud leakage, control/bidi-character injection, local settings/dictionary tampering. Out of scope — same-user malware, admin/root, compromised OS/WebView2, hardware keyloggers. Residual risks — swap/hibernation, OS crash dumps, whisper.cpp internal state buffers.

| Area | Risk | Required mitigation |
| --- | --- | --- |
| Model download | A tampered file could exploit the C++ model parser | Checked-in manifest per model: fixed HTTPS URL, byte size, **SHA-256 computed by us** (whisper.cpp publishes only SHA-1), licence. Download to a temp file created in the destination directory (`tempfile`/`create_new`), enforce a max size, HTTPS only, verify SHA-256, atomically rename. Verify again before loading. Never load an unverified file. |
| Model parser / CVEs | `whisper-rs-sys` 0.15.0 vendors whisper.cpp **1.8.3**; upstream is 1.9.6. NVD lists 6 whisper.cpp CVEs (2025–2026): CVE-2025-14569 (UAF in CLI `read_audio_data`), CVE-2026-10298 (NULL deref in model load, ≤1.8.2), CVE-2026-17512 (OOB read in `log_mel_spectrogram`), CVE-2026-17513 (assertion in `ggml_ftype_to_ggml_type`), CVE-2026-110810 (OOB read in `whisper_model_load`, ≤1.9.4, **fixed in 1.9.5**), CVE-2026-150756 (OOB read in `whisper_encode_internal` via whisper-server, not used here) | Load only hash-verified official models. **Never load user-supplied model files in-process** — reject them or require a known hash. Track whisper-rs/whisper.cpp releases and bump or vendor/patch whisper.cpp 1.9.5+. Keep `cargo audit`/`cargo deny` in CI. |
| Shell-outs (Linux) | Dictated text starting with `-` or containing shell characters could be misread; argv leaks text via `/proc/<pid>/cmdline` | `Command::new(...).args(...)` with **no shell**; pass text via **stdin** (`wtype -`), never argv; use `--` where a tool supports it; never `sh -c`. `ydotool type` takes argv — avoid or document the leak; `ydotool` is AGPLv3 and needs root `/dev/uinput`. |
| Control and bidi characters | A newline in a transcript could press Enter in a terminal; bidi controls (Trojan Source, CVE-2021-42574) can visually reorder text; zero-width chars can hide content | Mandatory `sanitize.rs` allow-list policy before every injection (section 9, item 1), covered by property tests. `enigo` maps `\n` → Return and `\t` → Tab on Windows — verified. |
| UIPI / elevated windows | `SendInput` is blocked by UIPI and fails silently (neither `GetLastError` nor the return value indicates UIPI) | Pre-check the foreground window's process integrity level (`TokenIntegrityLevel`) before injecting; show a clear message and skip injection. |
| Clipboard fallback | Dictated text enters Windows clipboard history / cloud sync; restoring clobbers a clipboard the user changed | Set `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory=0`, `CanUploadToCloudClipboard=0` via raw Win32 clipboard calls; restore only if `GetClipboardSequenceNumber()` is unchanged; never restore non-text data with a text-only backup; detect non-text content and warn. |
| Tauri webview | A compromised frontend could call backend commands | Strict CSP (section 8, item 4), no remote content, no `withGlobalTauri`, devtools off in release. **App command ACL:** declare commands with `AppManifest::commands` and grant per window in capabilities — without it all app commands are callable from every window. Pill capability gets almost nothing; `global-shortcut`/`clipboard-manager` default permissions are empty; do not grant `store` to the pill. Validate every IPC argument in Rust and check the calling window label in sensitive commands. Consider `freezePrototype: true` and the `isolation` pattern. |
| Transcript and audio leakage | Dictation can contain passwords, private messages, medical or financial details | Audio in memory only; `Zeroizing<Vec<f32>>`/`Zeroizing<String>` for capture, resampled audio, transcripts, clipboard backup and history; drop/zeroize on every path. Never write transcripts/audio/prompts to logs (disable whisper.cpp `print_progress`/`print_timestamps`, which default to true). History is **opt-in** and off by default, bounded, clearable. Scratchpad is memory-only, cleared on hide, never in `localStorage`. |
| Dictation into the wrong window | Text lands in a password field or chat the user did not intend | Show a brief pill state; hard cancel chord (`Ctrl+Alt+Esc`, not bare Esc) during recording/transcribing; foreground-process blocklist (password managers, banking apps); undo only when the same window is still foreground. |
| Wayland | Global shortcuts and injection are restricted by the protocol; `ydotool` needs broad `/dev/uinput` access | Prefer the `GlobalShortcuts` portal (GNOME 48+/KDE; Hyprland manual binding) and `wtype` via stdin (wlroots) or libei; document `ydotool` risks and AGPLv3; keep Wayland as a later milestone. |
| macOS permissions | Accessibility permission is broad (keylogging/control); microphone TCC | Check/prompt with `AXIsProcessTrustedWithOptions`; add `NSMicrophoneUsageDescription` and `LSUIElement` to `Info.plist`; explain the permission in onboarding. |
| Supply chain | `whisper-rs` compiles C++; many crates | Commit `Cargo.lock`, build with `--locked`, pin versions, run `cargo audit` (and `cargo deny` optionally) in CI, pin GitHub Actions by commit SHA, `npm ci` with committed lockfile, pin Rust toolchain (≥ 1.94 for Tauri plugins), keep dependencies minimal. |
| Settings and dictionary tampering | Another process edits settings or dictionaries | Store in the per-user app data directory; validate and size-limit loaded JSON; cap dictionary entries; reject control/bidi characters in dictionary values; never execute anything from settings. |
| Multiple instances | Two copies fight over hotkey and mic | `tauri-plugin-single-instance` registered first; ignore second-instance argv except to show settings. |
| Distribution | Unsigned installers raise SmartScreen/Gatekeeper warnings and are easier to impersonate | Code-sign on Windows (`bundle.windows.{digestAlgorithm, certificateThumbprint, timestampUrl}`); sign and notarise on macOS; publish checksums. |
| Auto-update (if added later) | Downgrade to an older signed artifact via an unsigned endpoint response | `tauri-plugin-updater` requires a `pubkey`; set `requireSignedVersion: true` (default is false; the source documents the downgrade attack); never enable `dangerousInsecureTransportProtocol` or invalid-cert flags; never grant updater permissions to the pill. Skipping auto-update for v1 is reasonable. |
| Residual secrets | `zeroize` is best-effort (allocator copies, stack spills); swap, hibernation, crash dumps; whisper.cpp frees without zeroing | Zeroize app buffers; drop state then context on quit; document residual risk honestly. |
| Honest claims | "Zero cloud calls" is only true after the model is downloaded; WebView2 is an OS component with its own update/telemetry behaviour | State clearly in docs and UI: audio and text are never sent anywhere; the app's only network request is the model download (which reveals IP/time to the model host). Offer a manual model import for fully offline setups (hash-verified only). |

---

## 11. Phase 5: UI and settings (`src/`)

1. **Pill (`pill.html`, `pill.ts`):** compact dark pill with a pulsing mic dot, a live level bar, and status text (`Listening...`, `Transcribing...`, `Typing...`, short error text). Never takes focus; ignore cursor events.
2. **Settings (`index.html`, `main.ts`):**
   - Rebind the PTT hotkey (with conflict detection) and the undo/cancel chords.
   - Choose the microphone (store device id/description; handle missing device → default).
   - Model manager: download, verify, switch, delete; show size, source URL, SHA-256 (short form), licence and hardware recommendation; import only hash-verified local files.
   - Output mode: Roman / Devanagari; capitalisation on/off; punctuation on/off.
   - Injection mode: type / paste / per-app overrides; blocklist.
   - **User dictionary editor** for names and jargon (Devanagari and Latin tokens), with validation feedback.
   - Maximum recording length and silence threshold.
   - Privacy: history opt-in, clear history, "what is stored" explanation (including residual risks).
   - **Scratchpad** to test dictation and see raw vs. converted output side by side (memory-only, cleared on hide, rendered with `textContent`).
3. Keep the UI light: no heavy frameworks unless needed. Render all transcript/error/dictionary text with `textContent`, never `innerHTML`.

---

## 12. Phase 6: Hardening, packaging and later features

1. Cross-platform conditional compilation guards (`#[cfg(target_os = ...)]`) kept intact; build and smoke-test on Windows first, then Linux X11, then macOS.
2. Installer and signing (section 10). Test fresh-machine install, including the model download flow and microphone permission prompts.
3. Crash handling: if the app dies mid-recording, no audio persists on disk.
4. Performance and memory checks:
   - Record idle RSS with the model loaded, peak RSS/VRAM during 5 s and 60 s dictations, model load time, and time to first token.
   - **Leak protocol:** warm up, record baseline Private Working Set / `VmRSS`, run 100 dictations (including max-length and cancel/timeout paths), measure every 10; expect flat after warm-up. Tools: Windows Task Manager / `Get-Process` (`WorkingSet64`, `PrivateMemorySize64`), `dhat` in debug builds, heaptrack (Linux), Instruments (macOS).
   - Check for leaks in audio buffers, `FullParams` usage, event listeners, history and Tauri windows.
5. **Optional later features** (not in the first release)
   - A small local language model to fix spelling/punctuation. It costs RAM and latency, so it must be opt-in.
   - Streaming partial transcription (type as you speak). Complex and less accurate; only after the core is solid.
   - Voice commands ("new line", "delete that"), handled by a small keyword layer before injection.
   - Wayland support via the GlobalShortcuts portal + wtype/libei.
   - Per-user adaptation: log corrections (opt-in) to grow the dictionary.

---

## 13. Verification and acceptance criteria

**Accuracy (the main goal)**

- [ ] Phase 0 report exists with model/setting comparison (raw + normalised WER/CER, p50/p95 latency, RTF, peak RSS/VRAM, hallucination rate, prompt-leak rate, script mix) and a recorded decision.
- [ ] On your own test set, WER/CER meet the target set in Phase 0, and a regression run is part of CI or a documented manual step.
- [ ] English words come out as correct English spellings (`meeting`, `email`, `project`), verified by tests built from real Whisper output.
- [ ] Hindi words use the agreed casual spellings (`hai`, `nahi`, `mein`, `kya`).
- [ ] Silence, noise-only, and prompt-active silence recordings inject **nothing**.

**Functionality**

- [ ] `cargo test --locked` passes, including converter, sanitiser, state-machine and ACL tests.
- [ ] Holding the hotkey shows the pill in under about 100 ms without stealing focus from the active editor (tested in Notepad, VS Code, Chrome, Windows Terminal).
- [ ] A 3 to 5 second Hinglish phrase is typed after release within a latency budget measured in Phase 0 (a realistic starting target: about 1.5 s on a 4 GB GPU, about 3 s on CPU with a smaller model).
- [ ] Holding modifiers when releasing the hotkey does not corrupt the injected input.
- [ ] A missed release event ends recording at the maximum length; raw capture memory is capped at `max_secs × device_rate × channels`.
- [ ] Clipboard fallback restores the previous text clipboard only if the sequence number is unchanged; direct typing leaves the clipboard untouched.
- [ ] Only one app instance can run.
- [ ] Idle RSS with model loaded is within the Phase 0 budget; RSS is flat (within noise) after 100 dictations.

**Security**

- [ ] Model files are loaded only after SHA-256 verification (at download and again before load); no user-supplied model is parsed in-process.
- [ ] Injected text never contains C0/C1 controls, DEL, newlines, tabs, bidi controls, zero-width characters or line separators (property-tested).
- [ ] No shell is invoked for any external command; arguments are passed safely; transcript text is never passed in argv.
- [ ] UIPI pre-check refuses injection into a higher-integrity foreground window with a clear message.
- [ ] Clipboard fallback sets the Windows exclusion formats and never restores non-text clipboard data.
- [ ] The pill window cannot invoke settings/model commands (ACL test); `global-shortcut`/`clipboard-manager`/`store` permissions are not granted to the pill.
- [ ] No audio or transcript is written to disk or logs by default; scratchpad is cleared on hide.
- [ ] `cargo audit` is clean or each finding is documented; whisper.cpp CVEs are tracked and the pinned version is recorded.
- [ ] CSP is strict (no `data:`/`blob:` in `script-src`, `connect-src ipc: http://ipc.localhost`), `withGlobalTauri` is off, devtools are off in release.
- [ ] Undo refuses when the foreground window changed; cancel chord is unregistered on every exit path.

**Release**

- [ ] `npm run tauri build` succeeds on Windows, with Linux and macOS guards intact.
- [ ] Windows installer is code-signed (or the lack of signing is documented).
- [ ] `Info.plist` contains `NSMicrophoneUsageDescription` and `LSUIElement`; macOS build is signed/notarised or documented.

---

## 14. Execution order summary

1. **Phase 0a:** raw ASR matrix and decision gate (models, language mode, Hinglish fine-tunes, VAD, decoding).
2. **Phase 0b / Phase 1:** three-layer converter with realistic tests and golden convention pairs; re-run end-to-end.
3. **Phase 2:** audio capture, Silero VAD, Whisper runner, verified downloader (headless), memory budgets.
4. **Phase 3:** Tauri shell, single-instance, AppManifest ACL, capabilities, CSP, hotkey, state machine.
5. **Phase 4:** injection (direct typing first, clipboard fallback with exclusion formats and sequence check), sanitiser, UIPI pre-check, undo.
6. **Phase 5:** UI and settings.
7. **Phase 6:** hardening, signing, packaging, leak protocol, optional features.

Security items from section 10 are implemented inside the phase where the related code is written, not deferred to the end.

---

## 15. Appendix: verified API reference (2026-12-25)

| Topic | Verified fact |
| --- | --- |
| `whisper-rs` 0.16.0 features | `coreml`, `cuda`, `hipblas`, `intel-sycl`, `metal`, `openblas`, `openmp`, `vulkan`, `raw-api`, `log_backend`, `tracing_backend`. No `accelerate`. `vulkan` needs `VULKAN_SDK` at build time and links `vulkan-1`/`vulkan`. |
| `SamplingStrategy` | `Greedy { best_of: c_int }`, `BeamSearch { beam_size: c_int, patience: c_float }` (patience unused). |
| `FullParams` setters | `set_language`, `set_initial_prompt`, `set_no_context`, `set_suppress_blank`, `set_suppress_nst`, `set_no_timestamps`, `set_single_segment`, `set_n_threads`, `set_n_max_text_ctx`, `set_audio_ctx`, `set_temperature`, `set_temperature_inc`, `set_entropy_thold`, `set_logprob_thold`, `set_no_speech_thold`, `set_print_progress`, `set_print_timestamps`, `set_vad_model_path`, `enable_vad`, `set_vad_params`. |
| `FullParams` caveats | No `Drop` → leaks on `set_language(Some(..))`, `set_initial_prompt`, `set_vad_model_path(Some(..))`, and the three `*_callback_safe` setters. `set_abort_callback_safe` is unsound (type-confused trampoline). Safe callbacks are not panic-safe. |
| Output access | `state.full_n_segments()`, `state.get_segment(i)` / `state.as_iter()`, `segment.to_str_lossy()`, `segment.no_speech_probability()`, `segment.get_token(i)` → `WhisperToken::{token_probability, token_data, token_id}`. |
| VAD | `WhisperVadContext::new(model_path, WhisperVadContextParams)`, `segments_from_samples(WhisperVadParams, &samples)`, `detect_speech`, `probabilities`. Defaults: threshold 0.5, min speech 250 ms, min silence 100 ms, speech pad 30 ms, overlap 0.1 s. `WhisperVadContext::new` leaks the path string once. |
| `cpal` 0.18.2 | `build_input_stream(config: StreamConfig, data_cb, error_cb, timeout: Option<Duration>)`; `Stream: Send + Sync`; `play()` required; `pause()` may be unsupported; `ErrorKind` includes `DeviceChanged`, `DeviceNotAvailable`, `DeviceBusy`, `PermissionDenied`, `StreamInvalidated`, `HostUnavailable`; `default_input_device() -> Option`. |
| `rubato` 5.1.1 | `Fft`, `FixedSync`, `Resampler`; `process_all` / `process_all_into_buffer` for clips; `process_into_buffer` for real-time; `audioadapter` buffers. |
| `enigo` 0.6.1 | `Enigo::new(&Settings::default())`, `Keyboard::text(&mut self, text: &str)`, `Keyboard::key(Key, Direction)`. Windows `text()` maps `\n` → Return, `\t` → Tab, skips `\r`, errors on `\0`. macOS `fast_text` chunks 20 chars. X11 has no fast-text path (per-char `Key::Unicode` + keymap remap). Wayland/libei features are experimental. |
| `global-hotkey` 0.11.0 | `Released` delivered on Windows (10 ms `GetAsyncKeyState` polling), macOS (Carbon released event), X11 (`KeyRelease` with detectable auto-repeat). Handler runs synchronously on the emitting thread. |
| Tauri window config | `focus`, `focusable`, `visible`, `alwaysOnTop`, `skipTaskbar`, `decorations`, `transparent`, `shadow`, `resizable`, `acceptFirstMouse`, `visibleOnAllWorkspaces` (unsupported Windows). `macOSPrivateApi` is a no-op since 2.12.1. |
| Tauri ACL | App commands are allowed to all windows by default; restrict with `tauri_build::AppManifest::new().commands(&[...])` + per-window capabilities. `global-shortcut`/`clipboard-manager` default permissions empty; `store` default allows all operations. |
| Tauri CSP | Tauri injects nonces/hashes into `script-src`/`style-src`; set `connect-src ipc: http://ipc.localhost`; `freezePrototype` default false; `pattern: isolation` available. |
| Tauri tray | `tauri` feature `tray-icon`; Linux uses `libappindicator`; tray click events unsupported on Linux. |
| Tauri single-instance | Register first; callback receives `argv`/`cwd`. |
| macOS Info.plist | `src-tauri/Info.plist` or `bundle.macOS.infoPlist`; add `NSMicrophoneUsageDescription`, `LSUIElement`. |
| Tauri updater | `pubkey` required; `requireSignedVersion` default false (downgrade attack documented); dangerous transport/cert flags exist. |
| `zeroize` 1.9.2 | `Vec`/`String` zeroize full capacity; `Zeroizing<Z>` wrapper; caveats: allocator copies, stack spills, swap/crash dumps outside scope. |

Evidence and full citations: `research/plan-review.md`.
