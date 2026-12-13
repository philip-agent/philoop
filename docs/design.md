# Architecture and boundaries

## Decision

Preserve the *calculation* that makes each signal. A versioned JSON project defines dependencies and a sample clock. An ordinary Python program can generate that project, write new processors, substitute algorithms, schedule events, run a search, or compute its own evaluation. The renderer has no tracks, bars, transport, required arrangement logic, agent identity, language model or network service.

The [engine research](engines.md) and [prior art](agents-research.md) led to a small host boundary. Existing headless systems already do arrangement, VST hosting, offline processing and automation. The useful experiment here is whether new code can change the computation itself and still leave a replayable graph, isolatable intermediate signals and reusable work. DawDreamer is close for JUCE/Faust graphs. Its block processing makes automation semantics backend-dependent. A complete DAW session engine would add timeline and state ownership decisions before a processor is written. Faust, Csound and SuperCollider can own compiled or stateful parts later, with the score, timing model, compiler settings, input hashes and binaries treated as dependencies.

Vectorized NumPy provides fast random access, double precision where the algorithm asks for it and memory-mapped array interchange. We use FFmpeg for independent measurements, the Steinberg interfaces for an optional Windows effect host and the published CLAP ABI for a small effect adapter. Neither native adapter is a general replacement for a mature host. Evaluate Minihost or another maintained executor with the same fixture suite before adding instrument buses, plugin GUIs, note routing and transport. Preserve format-specific control semantics and check redistribution terms before selecting a dependency.

## What should survive a change of producer?

Suppose a future agent can hear a better phrase boundary than today's producer can detect. It needs the full dry take, the backing it was played against, where each pass landed, and a way to try a new cut. A printed mix alone destroys that option. A fixed list of editing commands can make a new technique unnecessarily expensive. Keep both the original observations and a runnable explanation of the current choice.

Roomful is a separate producer that compiles a score into Endpin graphs and frame intervals. Roomful interprets musical time, estimates the relationship between device clocks and selects passages from takes. Another producer could use different methods for all three. Endpin's [transport](transport.md#play-order-and-replay) records applied jumps separately from graph edits. It exposes the observed frame mapping and capture gaps so later producers can revisit those choices.

The dependency runs from the producer to Endpin. An ordinary [project](format.md) with its declared inputs can render independently of the program that generated it. Store that program and evidence for the decision as attachments. Changing the selection logic alone can then leave computed signals reusable. Declare any code that actually processes audio on its node so it participates in cache invalidation.

## Execution modes

The clock determines the mode. **Live** follows hardware deadlines. **Batch** advances through project frames as computation finishes, which can be faster or slower than playback. A musician or an agent can use either mode, and both can run at once.

| Mode | Operations available today |
| --- | --- |
| Live | `perform` plays a signal graph. `record` captures dry input with optional monitoring. `play` streams a WAV. Graph sessions journal edits. Backing WAVs support repeated visits and seeks. An optional worker processes input through causal Python and CLAP inserts. |
| Batch | `preview` renders an excerpt. `render` commits one project. The `batch` helper schedules independent renders in parallel. A `patch` node runs a Live graph from frame zero. |

Rendering is an action. A single render is already a Batch operation. Buffering describes how audio is delivered, and continuous observation describes how often a consumer reads it. Neither determines the execution mode.

## Native boundary

Python owns editable graphs, Batch scheduling, analysis, arbitrary processors and the public API. Each worker selects the Rust mix kernel or the NumPy fallback once. The Rust C ABI borrows existing arrays for one port at a time. Sorted accumulation, mono broadcasting, float64 intermediate values and float32 stored arrays remain part of the project contract. The selected backend and native library hash enter the worker identity.

The [Rust audio process](transport.md) owns device streams, a bounded capture queue, a separate disk writer and an independent monitor queue. It accepts a finite plan over local standard input and runs without Python in the callback. Batch renders supply backing audio through WAV export. Recorded WAVs return to projects as sample nodes. C++ remains at the VST3 SDK boundary. The historical comparison harness also uses C++ to benchmark kernels.

The shared [signal graph](live.md) is the part of a project with a causal, bounded execution contract. Rust resolves names, checks routing and allocates state ahead of time. The audio thread evaluates one sample at a time, so an oscillator, sidechain or feedback delay keeps its state across arbitrary device partitions. The controller prepares replacements, sends numeric commands through a bounded queue and reclaims retired graphs. Read-only observation uses stamped rings. File rehearsal drives the same callback. The Batch worker invokes the same compiler and DSP over temporary float WAVs and includes the executable hash in patch recipes. An uncached patch currently evaluates its whole timeline.

## Batch lifecycle

1. The library and CLI serialize the same request. Validate the entire graph before starting a worker. Calculate the dependency closure of the requested targets with an iterative traversal. Reject ambiguous cycles in the full-buffer graph. Inside a Python processor the [block scheduler](feedback.md) can solve a network containing arbitrary positive sample delays. Both a noncausal offline process and a causal recurrence can appear in one project.
2. Run one clean interpreter per probe, render or standalone preview. Committed renders freeze each unique declared input under its SHA-256 digest. Snapshots use hard links where available and verified copies otherwise. Pin the digest of each external plugin file. The snapshot ID hashes the canonical JSON and all declared file hashes. Publish by directory rename. All declared files must exist even for partial renders. The caller's dict remains unchanged.
3. Walk the requested graph in dependency order. Hash the engine source and optional native adapter, platform, Python and NumPy identity, rate, length, seed, node name, definition, file contents and upstream identities. Volatile nodes and fresh renders add a random token, making their dependents miss too. Independent branches can publish the same deterministic object concurrently. Writers compare their output metadata with the winner and report disagreements. Concurrent misses may duplicate work.
4. A [committed revision](revisions.md) can reuse a verified prefix and resume its remaining computation. Whole signals remain available for arbitrary transforms. The store shares long signals in one-second chunks of little-endian float32 audio. Short signals use NumPy files. Each object has hashes, measurements and optional final state. Atomic publication protects readers from partial objects. Completed nodes survive a later failure. Discarded outputs use private job storage. A shared job lock covers publication through the final run manifest. [Collection](storage.md) requires exclusive access.
5. Reopen a manifest without executing code. Use `verify` to check snapshot inputs, graph layout, buffer and state hashes. These are local consistency checks without authentication. Use `checkout` for a writable copy. Keep project JSON and sources in version control. Snapshots are content-addressed revisions without Git history or synchronization. Assets, package builds and plugins have separate portability and licensing constraints. Keep an environment lock and reference audio with important releases.

The worker records Endpin, Python and NumPy versions. CPU instructions, plugin bundle resources and user-installed dependencies can still vary. Freeze external data explicitly. Load helper code via `c.module` from declared files. A bare import can resolve outside a snapshot. Project code shares interpreter globals within one render. Mutating libraries or reading the clock can invalidate caching assumptions. Mark those processors volatile and test cold renders. The hash identifies each resulting buffer independently of its cache key.

## Fault model

The default `ep.run` policy inspects declarations. The [sandboxed policy](sandbox.md) runs eligible previews in a restricted local Linux container. It never grants the worker direct access to the host store. The ordinary trusted renderer and plugin probe protect the controller against a worker crash while permitting access to the caller's files and credentials.

A render defaults to 120 seconds and 2048 MiB per worker. The watchdog includes process startup and snapshot work. Windows assigns the waiting child to a kill-on-close Job Object with a job memory limit before releasing the input gate. Linux uses a process group and a per-process virtual address limit. Other POSIX platforms get the watchdog and group cleanup without a memory ceiling. Each process sets common numeric library thread limits to one. Diagnostics retain the last 8192 bytes of worker output and identify the failing stage. Limits cover workers, not the calling program or files written to disk. A hard kill can leave unreferenced temporary files. There is no eviction service. Keep the store with any manifests that must remain readable.

## What still limits an agent

| Limiting case | Current behavior | Next acceptance test |
| --- | --- | --- |
| Multi-hour projects and large sample collections | Previews request intervals. Commits can share audio chunks and resume changed processors. Analysis, hashing and some scratch buffers still scale with duration. | Measure cold publication and verification costs, checkpoint duplication and multi-hour memory use. Keep comparing resumed output with fresh renders. |
| Fast feedback and heavy synthesis | Shortest positive delay limits network batch size. A single-sample Python callback is expensive. | Fuse those loops with compiled kernels. Compare impulse responses and nonlinear trajectories at several rates. Retain inspection points. |
| Repeated audition and very short jobs | A verified baseline accelerates sample and mix edits. Worker startup and full-timeline fallback can dominate custom DSP. Parallelism currently runs across experiments. | Track the [iteration benchmark](validation.md). Evaluate resettable workers against isolated cold runs, including state leaks, cancellations and deterministic restart. |
| Native plugins | Effects only, no universal bus negotiation, MIDI instrument host, tail extension or delay compensation. A failed plugin aborts the current worker. | Test diverse hosts with measured impulse latency, tempo, dynamic graph changes, per-instance crash recovery, note expression and state recall. Preserve dry signals. |
| Live audio and recording | Rust runs graph synthesis, monitoring, graph changes and capture. A separate worker can process monitor input. Playback and capture use independent clocks. | Measure physical loopback delay and drift under load, preserve hardware timestamps and test device loss. Stress double processing during crossfades. |
| Model listening | Local WAVs and arrays are available to any capable harness. Model audio input varies. | Run blind, level-matched controlled edits and repeats on each endpoint. Separate detection scores and preference from measured signal fidelity. |

A processor that needs the final sample of a song to produce the first one requires precomputation for Live playback. Preserve that freedom in Batch as Live gains more processing capabilities.
