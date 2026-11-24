# LiveTyper efficiency results

Benchmarks ran on an Intel i7-1185G7 laptop with four physical cores, eight logical
CPUs, integrated Intel Vulkan graphics, and CachyOS with KDE Wayland. The baseline
commit was `6da4043fab6e2f428b0b1998eb7e2093a9034519`.

The results below describe the efficiency build. The subsequent Linux meter update
was verified separately using recorded speech and a live Dictation.
See [meter verification](performance/meter-research.md#recorded-speech-verification).

## Results

Primary results use three fresh, serial, interleaved baseline/candidate pairs.
CPU percentages use 100% for one fully scheduled logical CPU.

| Measurement | Baseline median | Selected median | Result |
| --- | ---: | ---: | --- |
| Actual GTK app, microphone-open idle CPU | 3.854% | 0.502% | **87.0% lower**; exceeds 70% target |
| Whole-process idle voluntary context switches | 318.6/s | 51.9/s | **83.7% fewer**; exceeds 80% including audio threads |
| App polling alone: GTK, keyboard, capture health | about 131/s | about 5/s | about 96% fewer |
| Full-corpus production pipeline CPU time | 99.24 s | 63.58 s | **35.9% lower**; exceeds 30% corpus target |
| Full-corpus GPU engine time | 55.36 s | 55.31 s | Essentially unchanged |
| Short Dictations in actual GTK replay, process CPU | 13.14 s | 10.95 s | **16.7% lower**; smaller than corpus gain |
| Warm desktop release to last character | 519 ms | 487 ms | Within baseline variation; six takes per build |
| Final recognition errors | 8 / 607 words | 8 / 607 words | 1.32% in every final corpus run |
| Thirty-minute audio-buffer lifecycle peak RSS | 223.58 MiB | 4.01 MiB | Avoids retention/copying; **not whole-app RSS** |

Active pipeline CPU ranges were 97.71–100.21 s before and 63.42–63.64 s after.
This pipeline uses the production engine and resampler with real-time fixture delivery,
including model loading and finishing, but excludes GTK rendering and insertion.
The GUI CPU check includes those operations, using six five-second Dictations, but its
16 kHz test-audio hook bypasses the microphone/resampler. Do not promise a 30% gain
for every short Dictation or call the headless result a measured whole-GUI gain.

Context switches are a wakeup **proxy**, not a hardware wakeup count. Energy was not
measurable: RAPL counters were permission denied; the battery was full on AC with
`power_now=0`. These results do not establish joules saved, watts, or battery-life gains.

Earlier unpaired observations differ from the fresh controls: initial idle CPU was
3.07% and warmed corpus CPU was 112.97 s. Final claims use the fresh controls above,
not cache warming or the largest exploratory improvement.

## What changed

- Cache the resampler's repeating rational phases instead of recalculating trigonometry.
  The 48 kHz output is bit-identical to the original; other tested rates have numerical
  and frequency-response checks. Unusual rates retain the original calculation.
- Block on keyboard readiness and deliver GTK messages directly. Keep hotplug scans,
  shutdown signaling, active display cadence and idle microphone/unload checks.
- Request a supported capture period near 40 ms, preferring a power of two within
  50 ms. This machine accepts 2,048 frames at 48 kHz: 42.7 ms. Aligning with PipeWire's
  graph quantum removes extra audio wakes without the delayed first input of 48 ms.
- Size automatic Linux GPU host pools at live=1/Recast=3 here, using actual model
  device type. Preserve positive overrides and CPU/Windows defaults.
- Reuse successful settled Recasts only during appended **exact-zero** audio, with
  no Unchecked Words. New nonzero input resumes checking; the final Recast remains.
  Continuous speech still gets periodic Recasts with the original rest budget.
- Release fixed audio behind safe context and already-fed live input; borrow audio
  at finish. Preserve onset statistics through 100 ms summaries; retain complete
  audio when Text Trace is enabled.
- Fix a captured Recast-boundary duplication using unique multi-word context alignment.
  Tests protect genuine repetitions, shifted timestamps and the planned final cut.

The [experiment ledger](performance/experiments.md) records individual measurements,
rejected settings, additional leads and stopping reasons. A longer Recast rest reduced
GPU work but worsened checking freshness, so it was rejected. Q8 models and the Vulkan
backend remain unchanged.

## Quality, timing and memory checks

The fixed corpus has 14 cases, 167.351 s of audio and 607 normalized reference words:
short/warm/long speech, numbers, punctuation, quiet/noisy variants, pauses, silence,
and four public AMI excerpts. Many synthetic cases reuse one voice and related text.
Repeated playback is not an independent population of speakers or acoustic conditions.

Word-error normalization was fixed before optimization and was not changed to improve
scores. All final meeting times match. Existing errors remain: noisy `packed` → `have`,
`final copy` → `file copy`, three omitted words in AMI-827, and the clipped 0.39 s
`I can't` → `Yeah`. The long clip's one counted error changes from an occasional
extra `to` or British spelling in the baseline to British spelling in the candidate.
No newly observed meaningful word/number error appears in the pairs; this small
corpus does not prove population-wide equivalence.

Shared offline Parakeet word times give approximate freshness anchors for 600 of the
607 words. Across final runs, median visible-word lag was 542 → 521 ms, median
checked-word lag 1,777 → 1,764 ms, and median run-level checked-word p95 2,789 →
2,803 ms. The benchmark supplies each input block at its interval's start; the larger
candidate block can provide up to 23 ms more early audio. Small differences are not
claimed as display-speed improvements.

The automatic comparison flags median and tail increases above **both** 10% and
100 ms, changed text, and increased checked-word revisions. All five final flags were
investigated in [reviewed-flags.json](performance/reviewed-flags.json). Two single-run
checking tails exceed the fresh three-run maximum but stay within the earlier
repeated baseline range. The number revision is the existing `1145` → `11.45` time
format change; other text changes are punctuation, spelling or removed duplication.
No per-clip median latency crosses the review threshold. The largest increase is the
noisy clip's headless release median, 497 → 594 ms (+97 ms); final words are unchanged.

Actual desktop replay verifies cold plus three warm takes, short taps, cancellation,
and rapid Follow-ups, twice per build. Clean words match the fixture; short/cancelled
takes insert nothing. Native Linux Follow-ups still sometimes join sentences as
`door.The`; the baseline does this too. This is a recorded formatting limitation.

The selected microphone configuration passes both real-device lifecycle tests. In
the interleaved period probe, first samples arrived in 34–42 ms at 2,048 frames,
versus 27–67 ms at the default 512 frames. Production lifecycle rechecks observed
28–43 ms. Pre/post-roll state-machine tests remain unchanged and pass.

Fresh app-start-to-microphone-ready medians were 208 → 204 ms; model-loading medians
were 436 → 440 ms. “Cold” means models absent from the process; filesystem and shader
caches were not flushed. The first shader-cache discovery run is retained separately
and is not counted as an optimization.

Audio memory improves conditionally. Safe fixed boundaries retain a moving context
window; long unchecked number groups or failed Recasts can retain more. Text Trace
intentionally keeps the full recording. The real-model long test checks retained
audio, final words and identical onset statistics. Whole-process memory differs by
scenario: headless peak RSS medians were 250 → 237 MiB, while the short GUI replay
ended around 261 → 273 MiB. Do not infer a whole-app 98% reduction from the buffer probe.
Models still dominate reported GPU storage (roughly 1.5 GiB while loaded); unloading
leaves about 36 MiB of backend resources. RSS and DRM memory can overlap and are not added.

## Validation and artifacts

- 128 ordinary Rust tests passed; eight real-model tests and both real-microphone tests
  passed. The selected period was rechecked on the real microphone after selection.
- Forced final-decode failure preserved correct clean text through the Draft fallback.
- Five Python measurement/quality-calculation tests passed.
- `cargo fmt --all -- --check`, strict all-target Clippy, and `git diff --check` passed.
- Both model hashes, every pinned corpus file, the corpus archive and the unchanged
  installed binary were verified. Windows desktop behavior was not exercised here.

[metrics.json](performance/metrics.json) contains per-run values and reductions.
[comparison.json](performance/comparison.json) retains automatic flags and paired text.
[candidate-provenance.json](performance/candidate-provenance.json) records selected
source and binary hashes. Companion JSON files preserve idle, engine, desktop, memory
and timing results. Verbose samples, logs and frozen binaries remain under ignored
`target/performance/`: final pairs in `confirmation-final`, selected binaries in
`selected`, and fresh idle pairs in `idle-confirmation`.

The pre-update installed executable pointed to an older modified source tree; its exact
build flags were unproven. It was not the comparison baseline. Both measured builds use
release optimization, identical native flags and the Vulkan feature. See
[baseline provenance](performance/baseline-provenance.json) and the selected provenance.

## Reproduction

Restore the exact public/generated corpus without a TTS or matching FFmpeg installation:

```sh
python scripts/performance.py restore tests/fixtures/performance-corpus.tar.xz target/performance/corpus
```

Origins, modifications, attribution and hashes are in
[PERFORMANCE-CORPUS.md](../tests/fixtures/PERFORMANCE-CORPUS.md), the corpus manifest and
provenance. The archive includes support fixtures used by ignored model tests.
Copy the restored `tts-*` WAV/TXT files into `tests/fixtures/` to run those tests.

Use the Vulkan and SPIR-V headers installed on your system. If they are outside the
default search path, point CMake and the compiler at your SDK. The benchmark set the
same native flags for both builds. The commands below include a CBLAS link workaround
for Linux systems that package CBLAS separately from BLAS.

```sh
export TRANSCRIBE_CMAKE_ARGS='-DGGML_NATIVE=OFF -DGGML_AVX=ON -DGGML_AVX2=ON -DGGML_FMA=ON -DGGML_F16C=ON -DGGML_BMI2=ON'
cargo rustc --release --locked --bin livetyper -- -l cblas
cargo rustc --release --locked --example performance -- -l cblas
cargo rustc --release --locked --example desktop_performance -- -l cblas
cargo rustc --release --locked --example memory_performance -- -l cblas
RUSTC_WRAPPER="$PWD/docs/performance/rustc-with-cblas.sh" cargo test --release --locked --bin livetyper -- --test-threads=1
RUSTC_WRAPPER="$PWD/docs/performance/rustc-with-cblas.sh" cargo test --release --locked --bin livetyper -- --ignored --skip scratch_pad_responds_to_recorded_speech_and_pauses --test-threads=1 --nocapture
```

Rebuild the baseline in a separate checkout of the commit above. Copy
[baseline-harness.rs](performance/baseline-harness.rs) into its `examples/performance.rs`.
For desktop replay, apply [baseline-desktop.patch](performance/baseline-desktop.patch)
and copy [baseline-desktop-harness.rs](performance/baseline-desktop-harness.rs) to
`examples/desktop_performance.rs`. This adapter only adds the isolated application
identity and module paths; it preserves the original implementation and was rebuilt
successfully. Use the same commands/flags, then freeze each build under its own path.

Run comparisons serially, with no build or other heavy workload in parallel:

```sh
python scripts/performance.py app RESULTS/open.json BINARY always 20
python scripts/performance.py app RESULTS/closed.json BINARY dictation 20
BENCH_CAPTURE_48K=1 python scripts/performance.py run RESULTS/baseline.json BASELINE engine MODEL_DIRECTORY target/performance/corpus
BENCH_CAPTURE_48K=1 BENCH_CAPTURE_BLOCK_FRAMES=2048 python scripts/performance.py run RESULTS/candidate.json CANDIDATE engine MODEL_DIRECTORY target/performance/corpus
PYTHONDONTWRITEBYTECODE=1 python scripts/performance-desktop.py run DESKTOP_BINARY target/performance/corpus MODEL_DIRECTORY RESULTS/desktop
python scripts/performance-summary.py --word-times docs/performance/word-times.json target/performance/corpus RESULTS/baseline.json RESULTS/candidate.json
```

Desktop replay uses physical F8 and an owned GTK field, aborting on focus loss. It uses
a separate application identity/config and does not change the installed app, system
microphone selection or clipboard. Keep speech fixtures public/generated. Repeat three
interleaved pairs; inspect flags and word/number differences rather than aggregate scores
alone. Energy comparisons require a reliable counter unavailable in this environment.
