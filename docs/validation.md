# Validation and repeatable experiments

## Rust Batch compatibility

Run the runtime suite from the checkout root. Cargo builds the library and both executables. These tests use temporary files and synthetic audio. They require neither Python nor an audio device.

```sh
cargo test --manifest-path core/Cargo.toml --locked
```

For [editable processors](processors.md#verification), opt in to real source builds separately. Use `cargo test --manifest-path core/Cargo.toml --locked --features preserve-order --lib mix_` to exercise canonical mix ordering in applications that enable serde_json insertion order. New renders mark the sorted port convention in their environment to prevent reuse of stale sums and downstream signals. Previous manifests still verify and export their original audio.

Add `--no-default-features` for a headless build. The [Batch tests](../core/src/batch/tests.rs) cover validation, WAV and MIDI codecs, sampling, mixing, replay, snapshots, cache integrity and incremental renders. The [store tests](../core/tests/collection.rs) check physical accounting, locks and collection using disposable stores. A [Rust test processor](../core/src/batch/tests/checkpoints.rs) exercises the host callback and compares resumed audio and state against a fresh render. The [standalone CLI tests](../core/tests/native_batch.rs) run the binary with an empty search path. They exercise discovery, parallel jobs, project checkout, float and PCM16 exports and execution without an interpreter. The [session tests](../core/tests/session.rs) rehearse from files and verify the final report. The [sandbox tests](../core/src/batch/tests/sandbox.rs) cover input framing, container policy and native guest output without launching Docker. When GCC or Clang is available, they also compile a synthetic CLAP effect and check probing, state recall, monitor processing and recovery after a plugin exits the worker.

For Python integration, build the release core with `cargo build --manifest-path core/Cargo.toml --release --locked` and run `python -m unittest discover -v`. This suite exercises Python APIs, the scripting CLI, processors, worker isolation, monitor inserts, storage management and sandbox policy. The [interoperability tests](../tests/test_native_batch.py) read manifests in both directions, check the shared store lock, render a native target with an unavailable Python executable and compare Rust samples with an independent NumPy calculation.

Run `python examples/live_patch.py` to compare Live and Batch without using devices. For a historical comparison, render the same saved Glass Orchard project with `--fresh` in each checkout using separate stores, compare every node's `sha256` and null the two exported WAVs with `python -m airlathe compare`.

The [Glass Orchard experiment](../examples/glass/experiment.py) writes its workload, output hashes, individual null tests and timings to `artifacts/measurements.json`. The report stays local and includes environment details. Rerunning the experiment replaces it. The measurements and producer trial below date from when the runtime was called Endpin. Commands use the current Airlathe names. Timings vary with hardware and load.

## Live and Batch parity

Build the [Rust core](transport.md) in release mode. Run `python benchmarks/live.py --seconds 180` for the [shared graph benchmark](../benchmarks/live.py). On one Windows x64 run, 28 nodes and 4,308 events generated 8,640,000 stereo frames at 48 kHz. The instrument uses frequency modulation, envelope following and feedback delays. The cold Batch worker took 1.84 seconds. All three file rehearsals matched the Batch float32 samples byte for byte. The benchmark fails on output differences, incomplete takes, monitor queue loss or nonfinite graph signals.

| Frames per block | Taps | Blocks | Mean work | Maximum work | Full block budget | Over budget | Rehearsal wall time |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 128 | 0 | 67,500 | 10.5 µs | 99.9 µs | 2,667 µs | 0 | 1.23 s |
| 128 | 2 | 67,500 | 12.5 µs | 241.7 µs | 2,667 µs | 0 | 1.22 s |
| 511 | 2 | 16,909 | 47.4 µs | 286.4 µs | 10,646 µs | 0 | 1.10 s |

The benchmark runs unpaced with synthetic files. Timers measure work inside the output processor, including graph evaluation, routing and taps. Device scheduling, conversion, driver buffers and round-trip latency remain unmeasured. Crossfades can double DSP work. The [paced integration test](../core/tests/live.rs) separately checks scheduled control ramps, failed replacements, signal reads, crossfades and dry sample preservation. See [Live graphs](live.md) for the protocol and limits.

## Render, measure, revise

From the checkout root in PowerShell, run `.\airlathe.cmd script examples/glass/experiment.py`. This rebuilds the score, two alternatives, three WAVs and the JSON report. It uses a clean temporary object store for benchmarking, then leaves an ordinary persistent run for the selected piece. Copy any edits to generated files out first.

Glass Orchard renders to `artifacts/glass-orchard.wav`, a 21.6 second, 48 kHz stereo file. Its [score generator](../examples/glass/score.py) creates 198 events and 12 named signals with 24 total channels. It combines a time-varying inharmonic tine model, a rotating four-channel pad, independent bass and percussion, shared early reflections, a delayed cross-channel feedback loop, convolution and a lookahead sidechain. The [editable score](../examples/glass/project.json) can render without re-running its generator.

| Test | Wall time | Evidence |
| --- | ---: | --- |
| Initial render into empty store | 1.685 s | 12.8 times playback speed with all taps |
| Repeat, identical inputs | 0.268 s | 12 of 12 nodes reused |
| Two other arrangements in parallel | 1.247 s total | 5 of 12 nodes reused in each branch, 43.2 total seconds of music |
| Final output gain edit | 0.329 s | 11 of 12 nodes reused |
| Fresh replay of final snapshot | 1.687 s | All 12 arrays equal, zero peak and RMS residual |

Wall time includes worker startup, snapshotting, hashing, graph computation and cache verification. It excludes subsequent WAV export. The parallel trial includes scheduling and manifest publication. These measurements cover Batch mode. Meeting Live deadlines requires a separate timing test. Retaining all named taps cost 99,532,800 bytes before file headers, scratch space and earlier revisions.

1. Compare the generated `artifacts/sparse.wav` and `artifacts/woven.wav`. Their kick signals null and the pre-trim mix difference has RMS 0.05506. The two preview projects include identical linear trim of 0.65. See [sparse.json](../examples/glass/sparse.json) and [woven.json](../examples/glass/woven.json).
2. In the more elaborate answering arrangement, the initial output exceeded full scale on 408 channel samples and about 51% of one-sided squared FFT magnitude was below 100 Hz. The experiment reduced bass gain by 21% and raised the brush gain by 18%. It measured the rebalanced sum and adjusted the output ramp to target a sample peak of 0.86. These are choices for this score. The runtime imposes no production target.
3. The revised file has zero over-range samples. The float WAV readback matches the output buffer exactly. FFmpeg 8.0.1 measured −14.1 LUFS integrated, 3.9 LU loudness range and −1.3 dBTP true peak. Recheck with `ffmpeg -hide_banner -nostats -i artifacts/glass-orchard.wav -af ebur128=peak=true -f null -`. Use `NUL` in place of the last dash if desired on Windows.

## Incremental commits

Run `python benchmarks/revisions.py` from the checkout and repeat with `--original`. The [benchmark](../benchmarks/revisions.py) changes one note at 165 seconds of a three-minute song, commits with `base=run`, then replays the edited project in a new empty store with `fresh=True`. It checks every retained signal's hash, all checkpoint indexes and state hashes, the planner's predicted work, actual file lengths and manifest integrity. Each trial uses temporary stores. Allow several GB of disk space and 4,096 MiB per worker.

On one Windows x64 system the following measurements used a release Rust mixer, Python 3.12 and NumPy 2.x. Sizes use decimal MB and count hard-linked files once. Each row compares the same processor implementation before and after introducing shared chunks. Timings are from the new implementation, one trial per row.

| Three-minute project | Earlier edit growth | New edit growth | New audio payload | New checkpoint payload | Cold time | Edit time |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Whole-song processors | 484.05 MB | 324.15 MB | 323.71 MB | 0 | 23.06 s | 13.85 s |
| Checkpointed processors | 513.02 MB | 53.60 MB | 24.19 MB | 28.95 MB | 21.27 s | 4.57 s |

Both versions matched their own fresh replay across all 12 nodes. With checkpointing, 58 saved states matched and DSP processed 5,704,800 frames across seven affected nodes, down from 60,480,000 for a full recomputation of those nodes. The effects resumed at 162 seconds. The store reused 459.65 MB of audio, including repeated identical chunks at different positions. Growth fell by 89.6% for this edit. Earlier edits can change much more audio.

The tradeoff is more file operations. Cold renders were slower than the historical measurements below. New cold stores occupied 730.30 MB and 759.27 MB respectively. A full read of a chunked signal assembles a contiguous array. Complete hashing, analysis and copying earlier checkpoints still cost time and space. The [revision guide](revisions.md) covers bounded reads, replay conditions and fallbacks.

## Restricted previews

The [container tests](../tests/test_sandbox.py) exercised a local Linux Docker engine with cgroup v1 on Windows. The Python fixture checked that a host test variable and an undeclared sibling file were unavailable. It observed only loopback networking and no Docker socket. A Rust patch returned three exact samples through the restricted preview API. The Pulse example returned a 2,000-frame stereo excerpt. Unit tests cover cgroup v1 and v2 validation, invalid file references, missing limits, rejected output and controller timeouts. These are regression checks, not a security certification. See [setup and limits](sandbox.md).

## Eight short echoes

Run `python benchmarks/windows.py` from the checkout root. The [benchmark](../benchmarks/windows.py) pins a 24-second Pulse run, changes the echo gain from 0.31 to 0.07 and requests the dry voice and stereo echo at 48 kHz. Each short window starts 9,213 frames after a hit and lasts 240 frames. Times exclude baseline setup and the separate fresh reference render. Every returned sample matched that reference byte for byte.

| Request | Trial 1 | Trial 2 | Workers | Echo frames computed | Returned float32 bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Eight calls | 2.717 s | 2.446 s | 8 | 112,152 | 23,040 |
| Continuous passage | 0.300 s | 0.302 s | 1 | 1,022,019 | 12,098,880 |
| [Eight windows together](incremental.md#compare-distant-moments) | 0.262 s | 0.285 s | 1 | 112,152 | 23,040 |

These Windows x64 trials used Python 3.12.14, NumPy 2.3.5 and a release build. The echo needs 13,779 frames of history per window. Both short-window methods read the same 112,152 voice frames for DSP. Returned bytes exclude that context, verification, temporary files and manifests. No node required a full-timeline fallback. Timings vary with the host and the graph.

## Three-minute edit and audition benchmark before chunked storage

Run `python benchmarks/iteration.py` from the checkout root, or use `--quick` for a 21.6-second smoke test. The [benchmark](../benchmarks/iteration.py) expands Glass Orchard to 180 seconds at 48 kHz, with 1,782 events and 12 nodes. Each trial measures time through copying a usable five-second stereo clip, from 164 to 169 seconds. A one-second output gain dip or a single note velocity edit occurs at 165 seconds. The preview runs before the corresponding edited version is committed. The benchmark requires every edited clip to differ from the baseline and match the corresponding full render byte for byte.

These are medians across three distinct edits of each kind on one Windows x64 system with the Rust worker mixer, Python 3.12 and NumPy 2.x. A cold render took 11.88 seconds and added 829.66 MB. Verifying the baseline for repeated local edits took 486 ms once. Store growth counts each hard-linked file once, including JSON and headers, excluding temporary files and filesystem allocation overhead.

| Operation | Time to clip | Persistent growth | Evidence |
| --- | ---: | ---: | --- |
| Unchanged committed render | 661 ms | 7.7 kB | 12 cache hits |
| Gain edit, pinned preview | 11.6 ms | 0 | Read a slice of the sum, apply the curve in NumPy |
| Gain edit, isolated preview | 291 ms | 0 | Same interval, new worker and full hash checks |
| Gain edit, committed render | 970 ms | 69.32 MB | 11 cache hits |
| Note edit, isolated preview | 6.10 s | 0 | Three full-timeline fallbacks |
| Note edit, committed render | 7.69 s | 484.05 MB | 5 cache hits |

All nine previews matched. The gain plan skipped ten nodes. The note plan had to compute the instrument, feedback and convolution effect, and sidechain envelope over the full song. This is a measurable limit of [range previews](incremental.md) for existing stateful processors. A new range implementation needs boundary and replay tests before it can replace that fallback.

A separate 69,120,056-byte stereo WAV was reused across three metadata-only revisions. The new snapshot directories added 1,074 bytes total beyond the existing shared files, with zero fallback copies. Filesystems that lack hard links can use more storage. The benchmark uses a temporary store and 4,096 MiB per worker. Reserve several GB of free storage for the default trial.

## Resuming the same note edit

Run `python benchmarks/checkpoints.py` for three edits, or add `--quick` for one short trial. This [second benchmark](../benchmarks/checkpoints.py) applies an [opt-in adaptation](../examples/glass/blocks.py) of Glass Orchard to the same 180-second score. It preserves the original score and source files. The tines use bounded note history. The reverb and sidechain use three-second blocks with saved states every six seconds. The sidechain needs 192 frames of future input. Both preview modes use the same DSP implementation and can reuse unchanged signals.

On a Windows x64 run with Python 3.12, NumPy 2.x and the Rust worker mixer, the initial render took 10.76 seconds. Timings below are medians through copying the five-second stereo clip. The benchmark alternates the order of the two modes. Each note velocity edit occurs at 165 seconds and the clip spans [164, 169) seconds.

| Preview of the edited mix | Median | Frames computed across nodes | Frames requested from cached signals | Store growth |
| --- | ---: | ---: | ---: | ---: |
| Replay changed stateful processors from zero | 5.018 s | 41,952,192 | 33,120,384 | 0 |
| Resume both effects at 162 seconds | 0.773 s | 3,160,992 | 2,016,384 | 0 |

The baseline included 28,953,484 bytes of checkpoint payload. A restore read 998,396 bytes of state. Frame counts measure logical signal spans. Cache integrity checks may read additional bytes. The 6.5-fold preview speedup applies to this workload. An earlier edit, a changed source file or a different checkpoint spacing can change the result.

All six edited mix previews matched fresh full renders byte for byte. For the first edit the benchmark also compared all seven affected taps in both modes, including the tines, sends, space, harmony, ducking, sum and print. Neither mode added files to the baseline store.

The original whole-song FFT and the new block convolution have different rounding. On the 21.6-second reference arrangement the tines and send matched exactly. The final mixes had a peak absolute difference of 1.19 × 10⁻⁷ and an RMS difference of 3.81 × 10⁻⁹. Use the [same processor implementation](checkpoints.md) for exact replay comparisons.

## Native processing and simulated recording

The [transport tests](../core/tests/live.rs) drive the native audio executable over its JSON protocol. They cover a 16-channel recording, a partial stop and a controller disconnect. Hardware loopback remains untested. In a separate comparison of the Rust mixer and the NumPy reference on Glass Orchard, all 12 node hashes matched.

## Independent discovery and extension

A fresh Codex agent started without the implementation conversation and used the README, CLI and docs. The assignment specified creative and validation goals, including the documented CLAP test effect. It did not prescribe the composition or implementation. [Seven Steps Offshore](../examples/trial/README.md) records the resulting 7/8 score, decisions and friction. Run `.\airlathe.cmd script examples/trial/study.py` with GCC available. This regenerates `examples/trial/generated` and `artifacts/local/trial`.

* The agent wrote synthesis and an echo effect without changing runtime source, generated a WAV at half the project rate, routed eight signals, varied timing and pitch, and measured the intermediate tines and final mix.
* It set a native gain parameter from the measured peak. A new project using only saved plugin state reproduced that result. Separate fresh jobs for four projects matched all 32 node buffers and four plugin state blobs.
* About 18 grouped development interactions led to one reproducible command. The single-line schema was hard to read, prompting `describe --section api --pretty`. This was one agent in the same harness. Cross-harness productivity and model listening skill remain unmeasured.

To repeat this evaluation with another harness, supply only a checkout and the goals above. Log tool calls, time to first valid render, failed attempts, source edits outside the project, fresh-replay residuals and whether the agent can independently locate and revise one decision. Keep the musical choices open.

## Existing production and native plugins

[revisit.py](../examples/revisit.py) accepts an existing stereo WAV stem, matching MIDI and a trusted MSED VST3 binary. It cuts reverse grains at MIDI note onsets, alternates channels and automates the side mute. Run with `.\airlathe.cmd script examples/revisit.py stem.wav part.mid "$env:AIRLATHE_MSED_VST3"` after the [optional native build](vst3.md). Set the environment variable to your module path first.

The script compares the input excerpt with the imported samples, isolates the grain edit and the plugin contribution, then checks a fresh replay. It writes working copies to `artifacts/local/revisit` and stores snapshots and signals in `.airlathe/`. Both locations can contain private music, MIDI events and paths. Keep them out of public archives. Separate [MSED](vst3.md) and [CLAP](clap.md) checks document state recall, smoothing, startup variability and unsupported features.

## Optional Python plugin checks

```powershell
$env:AIRLATHE_MSED_VST3 = 'C:\Program Files\Common Files\VST3\MSED.vst3'
.\airlathe.cmd script -m unittest discover -v
```

Set that environment variable only when intentionally testing the installed MSED module. Without it the optional test skips. Python tests for the CLAP host use GCC or Clang. The Python API worker exit test checks that the error names the failed node, the earlier manifest remains valid and a subsequent render succeeds.

An exact sample match establishes numerical reproducibility for these inputs on this system. It does not measure perceived quality or establish that unrelated third-party plugins are deterministic.
