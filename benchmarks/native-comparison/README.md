# Historical comparison of native and Python audio processing

**Build a native recording and monitoring service first. Keep the Python authoring and offline APIs.** A performer needs a reliable way to record with the agent busy, disconnected or restarting. The clearest result here is that even a very fast Rust processor can miss its deadline if every audio block must enter a busy Python interpreter.

These are measurements from one Windows x64 machine with an eight-core desktop processor. The runtime and example are from `bf665b6`, when Airlathe was called Endpin. The toolchains were Python 3.12.14, NumPy 2.3.5, rustc 1.98.1, GCC 14.2 and Clang 19.1.7. The capture prototype uses a simulated input clock and a real file writer. This benchmark predates the [Rust transport](../../docs/transport.md). To repeat the comparison on a newer checkout with the Python mixer, set `AIRLATHE_MIX=numpy` before running.

## Recording and monitoring

The test processes 16 input channels at 48 kHz with independent gains, two stateful filter stages per channel and a stereo monitor mix. A 128-frame block has 2,667 microseconds available. Service times below include copying the dry input. Times are medians of three trial statistics. Each late-finish column counts missed simulated deadlines out of 2,250 full blocks per implementation.

| Monitor path | Idle median, µs | Busy interpreter p99, µs | Late with script in same interpreter | Late with script in separate process |
| --- | ---: | ---: | ---: | ---: |
| Python + NumPy | 382.1 | 3,359.5 | 134 | 0 |
| Python calling Rust | 5.1 | 2,832.3 | 66 | 0 |
| Direct Rust | 4.2 | 6.3 | 0 | 0 |
| Direct C++ with GCC | 4.2 | 6.8 | 0 | 0 |
| Direct C++ with Clang | 4.3 | 6.6 | 0 | 0 |

All paths met the idle deadlines at both 64 and 128 frames. Direct Rust and C++ left similar headroom in this monitor. The Python-to-Rust control case kept the same native calculations as direct Rust, adding an interpreter callback and a return through ctypes. A low median hid its late blocks under contention.

**Recording integrity and monitor timing are separate outcomes.** All 75 two-second synthetic takes across the regular scenarios had the same PCM hash, including tests with a 40 ms writer stall. One 16-channel take was placed at project frame 137 and replayed byte for byte with all 96,037 input frames and the expected silence on either side.

In a separate overload test, a 250 ms writer stall exhausted the 128 ms ring. The monitor met every deadline while the dry take lost 6,016 frames. The harness inserted silence in frames 7,168 through 13,183, logged the precise gap and preserved the position and value of every later sample. This validates detection and recovery in the test harness. A live device could lose samples earlier in the chain.

## Whole-project rendering

Median elapsed milliseconds over eight fresh renders of a 21.6-second, 12-node project per implementation. Only the instrument and decoder were substituted. All 384 measured node arrays matched the baseline hashes exactly on this system.

| Two processors | Entire render | Range | Tine instrument | Quad decoder |
| --- | ---: | ---: | ---: | ---: |
| Original NumPy | 1,721 | 1,687–1,796 | 473 | 64 |
| Rust | 1,602 | 1,562–1,629 | 323 | 45 |
| C++ with GCC | 1,625 | 1,602–1,698 | 368 | 45 |
| C++ with Clang | 1,595 | 1,570–1,619 | 331 | 44 |

Native substitutions cut end-to-end time by about 6–7%. The 6 ms difference between Clang and Rust was small relative to run variation. Reusing the original graph took 276 ms with 12 cache hits. Changing the final gain took 333 ms with 11 hits. Improving worker startup and cache verification deserves its own experiment. These figures provide no estimate of the benefit of a complete engine rewrite.

## Isolated block processing

Median elapsed milliseconds for 48,037 frames without pacing or recording, ten trials per cell. The one-call mix shows how much granularity matters to the existing array API.

| Implementation | Mix, one call | Mix, 128-frame blocks | Stateful monitor, 128-frame blocks |
| --- | ---: | ---: | ---: |
| NumPy | 0.131 | 4.236 | 142.458 |
| Rust | 0.078 | 0.181 | 1.363 |
| C++ with GCC | 0.082 | 0.094 | 1.347 |
| C++ with Clang | 0.077 | 0.092 | 1.341 |
| Python calling Rust | 0.078 | 0.447 | 1.598 |

C++ won this small-block gain mix. On the stateful monitor, Rust and both C++ builds were within 2% of each other. The roughly 100-fold gap to a Python loop here applies to the specific sample recurrence. It does not generalize to the full project or to bulk array operations.

## Recommended boundary

Make recording the first live feature. A musician should be able to arm an input, hear themselves over existing audio, start and stop a take and hear it back with a local control even if the agent is disconnected. Expose those same commands to scripts. Keep capture active if the controller exits, a plugin fails or an agent replaces the monitor mix.

1. Build a small Rust service for the device clock, input capture, playback and a preallocated causal monitor graph. Run a separate writer with enough buffering for measured stalls, recoverable chunks and explicit gap metadata. Save dry takes even if the performer hears effects. Let the user choose to print a processed signal too.
2. Give each take a clock origin, a sample range, a channel map and measured latency offsets. Preserve raw samples and placement separately so alignment is reversible. Use one timeline for recording, playback and the offline project. Accept prepared graph changes at a frame boundary and pre-render noncausal paths.
3. Keep Python for the public library, project authoring, analysis, offline nodes and experiments. Keep C++ available behind a narrow interface for plugin SDKs and optimized kernels. Keep Python callbacks, file I/O, compilation and plugin loading off the device thread. Test plugin execution in an isolated worker with a dry bypass on failure.

The choice of Rust for new service code is an engineering preference for ownership checks around buffers, queues and plan lifetimes. Both native toolchains have enough headroom on this fixture. Existing C++ plugin code can stay in place. Keep the service protocol independent of all three languages.

Before claiming device support, measure physical loopback delay and timing variation at multiple buffer sizes. Verify long overdubs against a known pulse train with concurrent offline renders, controller shutdown, plugin failure, slow and full disks and device loss. Confirm that the dry recording survives every recoverable failure, explicit gaps retain their original sample intervals and a reopened project plays each take at the measured position.

## Run locally

From the checkout root on Windows x64, with Python 3.11+, NumPy 2.x, MinGW-w64 g++ (POSIX threads), clang++ targeting MinGW, and rustc with its linker on PATH, run

~~~powershell
.\airlathe.cmd script benchmarks/native-comparison/run.py
.\airlathe.cmd script benchmarks/native-comparison/report.py
~~~

Use `--quick` on the first command for a smoke test. Both modes replace .airlathe/comparison.json by default. Pass --output FILE to the runner and FILE to the report script to keep multiple runs. The JSON includes compiler versions, individual graph and throughput timings, callback service percentiles, per-take deadline counters, explicit missing frame ranges and take hashes. Temporary builds, object stores and raw recordings are discarded. Review compiler output and local paths before sharing any data. No plugin, device, network or microphone is required.

Pass `--repo PATH` to measure a different trusted Airlathe checkout. The runner checks the selected runtime fingerprint and mixer identity against every worker manifest, including cached renders and replay. The JSON stores these under `graph.worker`. For pre-rename checkouts use the benchmark and launcher from a revision that still imports the former `endpin` runtime, such as `8f57bfc`. The backend labels in the graph table identify the two replacement processors. The bus mixer stays fixed throughout a comparison.

## What the measurements cover

* [build.py](build.py) builds [C++](dsp.cpp) twice and [Rust](dsp.rs) once for the local CPU, with optimization level 3 and no fast math. C++ floating-point contraction is explicitly off. [synth.cpp](synth.cpp) and [synth.rs](synth.rs) implement the same struck-tine equations with fused loops and reuse one exponential across modes. A C ABI lets the same caller own all buffers.
* [graph.py](graph.py) loads [Glass Orchard](../../examples/glass/project.json). The baseline uses the original Python processors. Each variant changes only the tines and moving quad decoder using [bridge.py](bridge.py). Every measured full render starts a fresh worker with an empty store. Timing covers the entire library call through manifest opening, including source and DLL snapshots, hashing, analysis and writing buffers. WAV export and comparison are outside the timer. Per-node times also include analysis and storage. One warm-up per backend precedes eight trials with rotating order. Each node's stored array hash is compared to the initial NumPy run. A mismatch triggers a peak-error calculation and errors over 1e-6 fail the run. Unchanged and gain-edited runs use a separate populated store.
* [blocks.py](blocks.py) generates 16 planar input channels and per-sample gains with NumPy seed 774. The mix sums alternating channels to left and right. The monitor subtracts a one-pole low pass, smooths the residual with a second pole, then applies the mix. The NumPy monitor uses a Python loop over time with NumPy operations across channels to preserve the exact float32 recurrence. This tests one implementation of a custom processor. Compiled Python extensions or vectorized filter libraries could close the gap. A control case enters Python through ctypes and immediately calls the same Rust kernel. Wet output and final filter state must match the one-shot reference byte for byte, including partial blocks.
* Unpaced trials process 48,037 frames each. One warm-up precedes ten trials per backend and block size, rotating the order. The outer clock measures the full driver call, including per-block instrumentation. Full-block service percentiles pool the ten trials. Clock resolution and cache behavior matter for tiny operations. The full-buffer case has only ten timing samples.
* [host.cpp](host.cpp) is the common C++ test driver, capture queue and writer for all kernels. For paced tests a normal-priority thread spins on one logical CPU to absolute positions on a simulated 48 kHz clock. Each of three trials covers 96,037 frames. Each block first offers dry input to a single-producer, single-consumer ring with room for 6,144 frames. A separate thread interleaves and writes float32 PCM. The 128 ms queue buffers disk delays only. It adds no intentional buffering to the monitored signal. The writer can be deliberately delayed after eight blocks.
* A late finish means start lateness plus elapsed copy and processing time exceeds one block period. Counts exclude the partial tail. The producer catches up if late. It can still read every synthetic input sample. A hardware driver may already have discarded that input. The disk check compares every byte to the source with only declared gaps zero-filled. The file close tests buffered I/O, with no power-loss durability guarantee. The replay test converts an intact take to float WAV and checks its placement after a fresh Airlathe snapshot render.
* For interference, an editor surrogate repeatedly runs a Python busy loop for approximately 3 ms then waits 7 ms, either in the same interpreter or in another process. The dedicated worker case approximates separation of control and rendering. The surrogate does not model a full agent session. These short runs cannot establish hard real-time behavior, round-trip latency or long-session reliability. The comparison isolates kernels and interpreter entry. A full Rust device host and a full C++ device host remain untested.
