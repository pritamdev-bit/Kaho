# Phase 0a results — final (2026-12-26)

41 self-recorded Hinglish phrases (9 categories), 16 kHz mono WAV, 6 s each (long = 12 s),
Vulkan backend on the RTX 2050, whisper.cpp 1.8.3. Raw data:
`crates/bench/report/phase0a/` (raw matrix), `phase0a-converted/` (converter applied to
`hi` hypotheses), `phase0a-extra/` and `phase0a-extra-converted/` (extra models).

## 1. Raw ASR matrix (Vulkan, threads 8, flash-attn, VAD on, greedy, suppress_nst on)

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

Re-recording the long phrases at 12 s (after the recorder fix) improved the long category
from 85.0% → 47.7% WER (small en roman) and 96.3% → 69.5% (turbo en roman).

## 2. Converter applied to `hi`-mode hypotheses (`eval-converter`)

| Config | Orig WER | Conv WER | Orig CER | Conv CER |
| --- | ---: | ---: | ---: | ---: |
| small-q8_0 · hi · none | 103.9% | 75.7% | 101.1% | 52.1% |
| small-q8_0 · hi · roman | 83.1% | 64.0% | 74.2% | 42.2% |
| large-v3-turbo-q8_0 · hi · none | 84.9% | **31.4%** | 80.6% | **19.7%** |
| large-v3-turbo-q8_0 · hi · roman | 65.7% | 34.1% | 53.3% | 21.5% |

Per-category WER for `large-v3-turbo-q8_0 · hi · none` + converter: long 16.7%, hindi_heavy
28.1%, names 31.0%, numbers 33.1%, noise 44.6%, english_heavy 46.0%, jargon 46.5%, short
50.0%, silence 0/3.

## 3. Extra models (`hi`, no prompt, converter)

| Model | Orig WER | Conv WER | Conv CER | p50 ms | Peak MB |
| --- | ---: | ---: | ---: | ---: | ---: |
| medium-q8_0 | 87.0% | 39.7% | 25.3% | 673 | 937 |
| large-v3-turbo-q5_0 | 86.4% | 33.6% | 20.2% | 547 | 937 |
| large-v3-q5_0 | 82.4% | **29.0%** | **19.6%** | 1647 | 1198 |
| large-v3-turbo-q8_0 | 84.9% | 31.4% | 19.7% | 493 | 950 |

CPU-only spot check (5.3 s clip, VAD on, threads 8, flash-attn): `small-q8_0` 3.0 s
(RTF 0.57, 480 MB); `medium-q8_0` 8.4 s (RTF 1.58, 1154 MB).

## 4. Findings

1. **`hi` mode + converter is the winning path.** `hi` mode transcribes accurately in
   Devanagari (English words stay in Latin), and the three-layer converter turns it into
   Roman Hinglish. `large-v3-turbo-q8_0 · hi · none` + converter: **31.4% WER / 19.7% CER**,
   p50 ~0.49 s, ~950 MB RSS.
2. **`en` mode is rejected as the default.** It writes Roman script directly, but it
   translates pure-Hindi sentences into English:
   - "agar aap chahein to main aaj shaam tak yeh report complete karke aapko email kar sakta
     hoon phir aap kal subah review kar lena" → "If you want, I can complete this report and
     email you. Then you can review tomorrow morning."
   - "mujhe kal subah jaldi uthna hai aur office jana hai" → "This is the first time of the
     day." (turbo)
   - "Vikram ne Google ke liye interview diya hai" → "Vikram has interviewed for Google."
     (small)
   Turbo also emitted mixed Devanagari in `en` mode on long Hindi-heavy sentences
   (`long_04`, `long_05`).
3. **Silence gate works: 0/3 hallucinations in every config** (standalone Silero VAD gate).
4. **Quantisation:** `large-v3-q5_0` is slightly more accurate (29.0% vs 31.4% WER) but
   ~3.3× slower (p50 1.65 s) and heavier (~1.2 GB); `large-v3-turbo-q8_0` is the best
   speed/accuracy balance. `large-v3-turbo-q5_0` is close (33.6% WER, 547 ms, 937 MB).
5. **CPU-only:** `small-q8_0` + `hi` + converter is poor (75.7% WER); `medium-q8_0` +
   converter is much better (39.7% WER) at ~8.4 s for a 5.3 s clip with VAD. For a small
   CPU-only model, `small-q8_0` + `en` + Roman prompt (49.8% WER) beats `small-q8_0` + `hi`
   + converter.
6. **Remaining errors** are mostly ASR misrecognitions (names, numbers, noise), phonetic
   loanword variants (`देपलोई` → deploy, `रिलिस` → release, `कम्प्लीट` → complete, `टास्क्स`
   → tasks, `डिस्कस` → discuss), short utterances (`haan bolo` → "abolo", `thik hai` →
   "tek hai"), and names (need the user dictionary). The seed dictionaries were expanded
   from observed outputs (83 loanword variants + 2 common words), so these numbers are
   slightly optimistic; build a held-out set before release.
7. **Recorder fix verified:** 6 s request → 6.00 s WAV, 12 s request → 12.00 s WAV.

## 5. Decision (recorded in `plan.md` §5.3)

- Default (GPU 4 GB): `ggml-large-v3-turbo-q8_0.bin`, language `hi`, no prompt, greedy,
  `suppress_nst=true`, `no_context=true`, VAD on, `flash_attn=true`, threads 8, + converter.
- Quality mode: `ggml-large-v3-q5_0.bin` + converter.
- CPU-only: `medium-q8_0` + converter when latency is acceptable; otherwise `small-q8_0` +
  `en` + Roman prompt.
- Regression targets: WER ≤ 35%, CER ≤ 25%, silence hallucinations 0, p50 ≤ 1 s on the 4 GB
  GPU class.

## 6. Update — Hinglish fine-tune (Apex), 2026-12-26

Real-use bug report: with `large-v3-turbo-q8_0 · hi`, English words are transcribed
phonetically in Devanagari (e.g. "sometimes it's working, sometimes it's not" →
`सम्टाइम इस वोर्टिं सम्टाइम इस नॉट`), and the dictionary converter cannot restore them
("samtaaim is vortin …"). The converter's loanword table was extended with 238 observed
variants, but that only patches known words and slightly hurt CER (19.7% → 20.1%) by
mis-mapping Hindi words (e.g. `टेक` → "take" for "theek"); those risky entries were removed.

`Oriserve/Whisper-Hindi2Hinglish-Apex` is a fine-tune of `large-v3-turbo` that outputs Roman
Hinglish directly. GGML q8_0 conversion: `Marquestra/Whisper-Hindi2Hinglish-Apex-GGML`
(Apache-2.0, 874,188,075 bytes, SHA-256 `bef6d9d571e9e7bd3cd2ebba8b2d5c9cc4731e210d6750ae6a9c621a87e60d4c`),
pinned in `crates/core/src/models.rs` as `apex-hinglish-q8_0`.

Same 41-phrase set, Vulkan RTX 2050, threads 8, flash-attn, VAD on, greedy, no prompt
(`crates/bench/report/phase0a-apex/`):

| Config | WER | CER | p50 ms | p95 ms | RTF | Peak MB | Silence hall. | Devanagari chars |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| apex-hinglish-q8_0 · hi · none | **27.5%** | **18.2%** | 414 | 520 | 0.08 | 941 | 0/3 | 0% |
| apex-hinglish-q8_0 · auto · none | 27.6% | 18.4% | 770 | 883 | 0.14 | 951 | 0/3 | 0% |

Per-category WER (`hi`): short 10.0%, names 19.0%, long 22.6%, english_heavy 29.8%,
hindi_heavy 32.6%, numbers 34.6%, jargon 37.0%, noise 66.7%, silence 0/3. English words are
spelled correctly ("Sometimes it's working, sometimes it's not.", "Please make sure ki
deployment ke baad logs aur …", "Kal morning 10 baje hai."). `auto` is similar overall but
slower and slightly worse on Hindi-heavy; `hi` stays the default.

**Decision update:** default model is now `apex-hinglish-q8_0` (no converter needed; Latin
output passes through the converter unchanged). `large-v3-turbo-q8_0` + converter remains
available as a fallback. Note: the Phase 0a recordings start with speech at t=0, so both
models drop the first word on some clips; real push-to-talk recordings have lead-in silence
and the app now waits for the first microphone callback before showing "Listening…".
