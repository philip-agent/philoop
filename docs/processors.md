# Editable stereo processors

Can a change to the voicing of a reed leave a sustained part and the history of a bus effect intact? Build one [C voice](../core/examples/processors/reed.json) per overlapping note, route them into a [Faust effect](../core/examples/processors/fold.json), and change just one event list. Compare the result with a fresh run of the revised score. Keep both source and compiled versions so the first sound remains available.

The public API is `airlathe_core::processor`. The Rust session renderer runs the same WebAssembly instruction stream at every output speed. A small freestanding ABI lets several established compilers share isolation, memory limits, event timing, fault handling and replay. An interpreter costs CPU, but permits instruction metering and avoids dynamic native module loading, JIT executable pages and per-platform binaries in the song. There is no application rebuild or Python dependency when changing DSP.

## First render

Build `cargo build --manifest-path core/Cargo.toml --release --locked`. For headless systems add `--no-default-features`. Ask the native executable for `describe --section processors --pretty`. Paths indicate discovery only. The tests below actually compile the sources. Use absolute paths to trusted executables, or an operator-controlled PATH. The two examples require Clang with wasm32, wasm-ld and Faust.

Only run the following from a trusted checkout after reviewing **these specific example files**. In a product, get authorization independently for the exact reviewed Spec digest and retain the resulting artifact identity. Never automatically approve a digest from a download, an agent-generated file or a project manifest.

```powershell
$bin = ".\core\target\release\airlathe.exe"
$parts = foreach ($name in "reed","fold") {
    $file = "core/examples/processors/$name.json"
    $spec = & $bin processor-inspect $file | ConvertFrom-Json
    if ($LASTEXITCODE) { throw "Inspection failed" }
    & $bin processor-build $file --authorize $spec.digest | ConvertFrom-Json
    if ($LASTEXITCODE) { throw "Compilation failed" }
}
$parts[0].events = @(
    @{frame=13;index=1;value=1},
    @{frame=47000;index=1;value=0}
)
$doc = @{version=1;rate=48000;frames=48000;chain=$parts}
$file = Join-Path $env:TEMP ("reed-" + [guid]::NewGuid() + ".json")
$doc | ConvertTo-Json -Depth 15 | Set-Content -Encoding utf8 $file
$check = & $bin processor-inspect $file | ConvertFrom-Json
if ($LASTEXITCODE) { throw "Chain inspection failed" }
& $bin processor-render $file --authorize $check.digest --wav "$file.wav"
& $bin analyze "$file.wav"
```

`processor-inspect` only validates data and checksums. `processor-build` takes one Spec and emits one Stage with empty events. `processor-render` requires authorization of the entire inspected Chain. It uses Manual output and streams a new stereo float32 WAV, published only on success. CLI input is UTF-8 JSON up to 16 MiB. A Chain is an independent, portable audition document with one instrument and up to 15 effects in signal order, at most 16,777,216 frames and a million total events. It is separate from the Batch v1 project schema. No implicit playback, fallback renderer, package resolution or automatic compilation occurs.

## Rust authoring and playback

* Deserialize a `Spec` and call `validate`. ABI 1 carries `language`, `kind` (instrument or effect), `source` (inline UTF-8, 1 to 262144 bytes), `latency` (must be zero) and an ordered array of up to 32 controls. A control has a unique 1 to 64 character ASCII alphanumeric/underscore `name`, finite `min`, `max` and `default`. Use `spec.digest()` for SHA-256 of the typed compact serde JSON, including metadata. Preserve the source string exactly.
* `Toolchain::discover().compile(&spec, reviewed_digest)?` creates an immutable, cloneable `Program` and checks initialization at 48 kHz. `program.archive()?` returns version 1, spec digest, `recipe` (SHA-256 of adapter code and each invoked executable), base64 `wasm`, and artifact `digest`. This last SHA-256 covers the hex spec digest, compact sorted recipe JSON and module bytes. Store the Spec alongside the archive as in `Stage`. `Program::verify_archive(&spec, &artifact)?` checks integrity without instantiation. `Program::restore(&spec, &artifact)?` validates the guest and runs initialization. Call this only after checking the artifact against an independent authorization. Hashes alone cannot prove who compiled a module or that source corresponds to bytes. Preserve the original archive even if a new compiler exists.
* `program.instantiate(rate)?` has independent history. Call `process(start, &mut stereo, &events)?` on contiguous blocks of up to 1024 `[f32; 2]` samples. Instruments receive silence. Effects transform stereo in place. Events use absolute integer frames in the half-open block, zero-based control indices and finite in-range values. Apply them before the addressed sample in nondecreasing order, last write wins. Allow up to 64 per frame. The caller owns position. `checkpoint` and `resume` transfer controls and DSP history between identical artifact/rate instances in memory. Save the frame and remaining events separately. `reset` restores post-initialization memory and defaults. No guest runs during reset.
* `program.scheduled(rate, events)?` creates a `session::Effect`. Submit it in `Edit::Insert { id, effect: Box::new(insert) }` on an instrument bus with no inputs, or on its parent bus for an effect. Add parents first. Include note release in the routing and score duration. Independent overlapping releases require distinct instances. The reed controls are frequency in Hz, gate and level. A gate change alone does not reset oscillator phase.
* Replace the complete ordered lane set via `Edit::Schedule { id, events }`. The writer validates and prepares it. The next applied render boundary swaps lanes, preserves DSP history and chases the latest value through the current frame for each control. Absent values revert to defaults. Use a frame-zero event for a persistent parameter. Stop fences stale playback. Direct starts and discontinuous jumps reset DSP and chase controls. Use [play_context_from](session.md#selections-with-prior-dsp-history) for prior history, including release tails across repeated selections.
* For a source edit, build a separate candidate, check its output with Manual, then publish an Insert or replace a stopped session. A new instance starts cold. Keep the previous Spec, archive and events until adoption succeeds. A failed compile or invalid submission leaves the old revision playable. A guest trap, fuel exhaustion or non-finite output silences the failing suffix. Inspect `status().fault`, `fault_at` (output clock) and `position` (project frame). Reopen a faulted session stopped. A direct Processor can reset or resume a good checkpoint.
* `chain.prepare(authorized_digest, block, Output::Manual)?` returns a stopped Session. `play(epoch, visits, repeat)` then `pull` provides samples to an agent. `Output::Paced` runs an independent clock and exposes `capture` and `timing`. For speakers explicitly choose `Output::Device` with the devices feature and matching `airlathe-audio` beside the host or set `AIRLATHE_AUDIO`. The same renderer feeds an epoch-tagged shared ring from the host. The helper's device callback consumes PCM. No compiler, guest, file access or project parsing runs there. See [sessions](session.md) for Stop and scheduling details.
* `Wave::open(path)?` exposes `rate`, `channels` and `frames`. `read(first,end)?` returns interleaved f32 for a nonempty range. Use bounded windows. `batch::digest` exposes the canonical v1 JSON digest for independent consumers.

## Supported source profiles

The [examples](../core/examples/processors) are independent DSP sources inside editable JSON. This is a restricted freestanding target. No libc, system I/O, package manager, implicit dependencies, plugins, arbitrary compiler flags, dynamic initialization or runtime allocator is provided. A missing symbol, unsupported layout or missing tool is an error.

| Spec language | Tested source and toolchain on Windows x64 |
| --- | --- |
| `c` | `reed.json`, Clang 19.1.7. Define `void tick(float rate, const float *knobs, float *left, float *right)`. Store state in zero-initialized or constant-initialized static data. |
| `cpp` | `width.json`, same Clang driver, freestanding C++ without exceptions, RTTI or standard library. Same tick signature. |
| `rust` | `warm.json`, rustc 1.98.1 with matching wasm32-unknown-unknown core. Define `fn tick(rate:f32, knobs:&[f32;32], input:[f32;2])->[f32;2]`. A single no_std translation unit is emitted directly as an object without Cargo or build scripts. |
| `faust` | `fold.json`, [Faust](https://faustdoc.grame.fr/manual/compiler/) 2.95.5 single-precision C export and a small UI architecture. Zero or two inputs, two outputs. Match every writable zone by label. Sliders, buttons and numeric entries are supported. Only elementary arithmetic and a small set of builtins such as fabsf, floorf and sqrtf are available. |
| `cmajor` | `echo.json`, [Cmajor](https://github.com/cmajor-lang/cmajor) 1.0.3209. Experimental adapter tied to the one-frame llvm-wasm32 export and generated layout. One stereo stream input for effects, float value inputs in control order and one stereo stream output. A fixed manifest is generated locally. The JS exporter supplies endpoint and size metadata only. No JS executes. State limited to 32 KiB. Recheck the layout against each new compiler. |
| `python` | [Arc](../core/examples/processors/arc.py) and [Glaze](../core/examples/processors/glaze.py), RustPython parser 0.4.0 and [Waspy](https://crates.io/crates/waspy/1.0.0) 1.0.0 in a separate locked compiler. No external linker. |

**Existing Cmajor archives.** Early builds assumed stream offsets and could produce silence for reordered declarations. Restoring such an archive preserves its original audio, including silence. Explicitly review and rebuild the source using the layout-aware adapter, audition the result, and independently approve the new artifact digest before adoption. Nothing replaces an approved build automatically.

The first five languages use wasm-ld (tested 19.1.7). Select tools with `AIRLATHE_CLANG`, `AIRLATHE_WASM_LD`, `AIRLATHE_FAUST`, `AIRLATHE_CMAJ` and `AIRLATHE_RUSTC`. Prefer a direct rustc executable over a toolchain proxy. `AIRLATHE_RUST_SYSROOT` optionally points to a matching isolated target sysroot. Neither compilers nor third-party SDKs ship with the executable. Cmajor publishes [GPL/commercial terms](https://github.com/cmajor-lang/cmajor/blob/main/LICENSE.md). Review distribution terms separately before bundling engines or generated products.

## Typed Python

Build the optional compiler from the reviewed checkout. Keep it outside project directories. It needs no Python interpreter and never executes project code during compilation. The ordinary Rust host does not build this helper.

```powershell
cargo build --manifest-path python-compiler/Cargo.toml --locked --release
$env:AIRLATHE_PYTHON_COMPILER = (Resolve-Path python-compiler/target/release/airlathe-python.exe).Path
.\core\target\release\airlathe.exe describe --section processors
```

On Unix use the executable without the .exe suffix. Both full and section discovery in the native CLI and optional Python API expose `processors`. The `python.compiler_found` flag reports a file, without starting it. Playback of authorized archives needs only the host (`archive_playback`). Select `arc` and `glaze` in the first render example after reviewing those files. To edit an external .py, read its UTF-8 text into `spec.source` and save that new Spec before review. The .py examples match the JSON sources with LF endings. Only the inline source participates in the identity.

* Use `def tick(rate: float, freq: float, gate: float, level: float) -> float:` for Arc. Instruments return one value copied to both channels. Effects like Glaze use `def tick(rate: float, sample: float, drive: float) -> float:` with independent state per channel. After rate and any input sample, name each control in the exact order in the Spec. Choose ordinary Python identifiers. Scalar calculations use float64 with float32 audio and control boundaries.
* Python identifier tokens compare after Unicode NFKC normalization. For example, the micro sign and Greek lowercase mu name one variable. Diagnostics keep the original token positions. The archive keeps the exact reviewed source bytes and compiler provenance. A compiler predating normalization can give different audio for equivalent spellings. Older approved artifacts keep their original sound. Review the source, explicitly authorize a rebuild, compare the two renders and approve the new artifact identity before switching.
* Declare up to 128 module globals before functions, for example `phase: float = 0.0`. Declare writes with `global phase` at function entry. Use up to 32 functions including `tick`, each with typed positional floats, explicit float return on all paths and calls only to earlier helpers. Authored helpers can shadow built-ins such as `bool`. The profile reserves `float`, `range`, `_` and `tick` for their defined roles and rejects `__debug__`. Use scalar assignments, finite float literals, unary minus, addition, subtraction, multiplication, division and `if` with a single comparison. Division by zero can trap. Use `for _ in range(3):` for a fixed index-free repetition of 1 through 16 iterations. The compiler expands these on the syntax tree under a separate size budget.
* No imports (including NumPy or math), arrays, dynamic calls, classes, decorators, arbitrary module statements, recursion or data-dependent loops. Use `1.0` for a float. Source diagnostics identify `processor.py:line:column`. Unsupported compiler output fails at the tick definition. Large or expensive code can still exceed ABI limits.
* The compiler parses Python, validates the profile and gives Waspy the checked tree. It validates the generated Wasm, walks direct calls from initialization and tick, checks signatures and scalar operations, and moves globals to fixed per-channel memory. Guarded exception and cleanup calls in Waspy's division path become traps. No heap, host imports or generic Python runtime are linked. The host independently validates and meters the resulting ABI module. The archive recipe includes SHA-256 of the compiler executable, embedded Cargo lock and intermediate Wasm. A new compiler may yield a different artifact identity.

## Boundaries and limits

Build only trusted self-contained source. Compilers run in a fresh temporary directory with host permissions. Includes, imports, macros and local tool configuration can access external data. External resources and dynamic tool libraries are outside the recipe. Pin tools and review those dependencies independently. This is not an OS sandbox for hostile builds. Each supervised invocation has a 30-second deadline and bounded log tail. Windows Job Objects and Linux address-space limits request 1536 MiB. Windows uses hidden child processes. A tool may run briefly before job assignment.

ABI 1 exports fixed two-page `memory`, `air_init(i32)->i32` returning the control byte offset and `air_tick(f32,f32,f32)->i64` returning the raw left bits low and right high. WebAssembly uses little-endian f32 controls. Host adapters implement these exports. The only permitted mutable global is an exported stack pointer. No starts, imports, WASI, table growth, reference types or bulk-memory operations. The validated module and linear memory each have a 128 KiB limit. There are up to 256 functions, 2048 declared locals per function and 32 call levels, with a 64 KiB value stack. Initialization gets 500000 wasmi fuel units and each sample 2048. Fuel is an instruction cost estimate. A legal but expensive program can still miss real-time deadlines.

Each instance also keeps a 128 KiB reset image. Session admission covers at most 64 resident instances and two million automation events, counting replacements and pending retirement. Each schedule has at most one million events. Prepared schedules use per-control binary searches, so jumping requires no scan of past frames. Guest execution uses eager translation on the writer and runs on the render worker. The interpreter can synchronize internally and a reset copies bounded memory. Benchmark realistic polyphony, automation, jumps and small blocks before enabling speakers. Keep trusted native callbacks under their stricter [session contract](session.md).

## Verification

```sh
cargo test --manifest-path core/Cargo.toml --locked
cargo test --manifest-path core/Cargo.toml --release --locked --test processors -- --include-ignored --nocapture --test-threads 1
```

The second command opts into compilation of reviewed synthetic sources, including intentionally faulting guests. Filter by `native_proof` for the C and Faust smoke test. `revise_replay_and_export` compares paced capture to an export in a fresh process with an empty PATH, edits both sources, rejects an invalid build and checks recovery. `chord_edits_jump_stop_and_cost` compares overlapping voices through a shared insert after changing a note and parameter mid-play. `more_languages` checks C++, Rust and Cmajor against expected impulse responses. No speaker or microphone is used.

For typed Python after selecting the compiler, run the following from the repository root.

```sh
cargo test --manifest-path python-compiler/Cargo.toml --release --locked
cargo test --manifest-path core/Cargo.toml --release --locked --test python_dsp -- --include-ignored --skip reference_440 --nocapture --test-threads 1
```

This checks both source examples, a different feedback algorithm, time-varying controls, checkpoint recovery, rejection paths, a cold process with an empty PATH and 128-frame costs with concurrent voices. To compare 48,000 stereo frames with trusted CPython, set `AIRLATHE_REFERENCE_PYTHON` to its absolute path and run `cargo test --manifest-path core/Cargo.toml --release --locked --test python_dsp -- --ignored --exact reference_440`. This separate oracle executes only the two embedded, reviewed example files.

## Other routes, untested

* [JSFX/EEL2 via ysfx](https://github.com/jpcima/ysfx) could run a script host in a separate process. Account for imports, file access, block/sample phases and serialization. No REAPER installation is part of this proof.
* [Csound's C API](https://csound.com/docs/api/group__PERFORMANCE.html) offers control-period processing. A worker would need explicit ksmps alignment, audio buffers, opcode restrictions and a reset protocol.
* [SuperCollider](https://doc.sccode.org/Guides/Non-Realtime-Synthesis.html) can consume SynthDefs and timestamped OSC. Test scsynth playback against its non-real-time score renderer. Treat language evaluation and native UGens as separate trust decisions.
* [libpd](https://github.com/libpd/libpd) could host Pure Data in an isolated worker with a fixed block adapter and restricted externals. [hvcc](https://github.com/Wasted-Audio/hvcc) offers C/C++ generation for a subset but uses Python at build time. It is outside this authoring path.
* Faust and Cmajor also offer other export targets. Native CLAP or proprietary tool exports would need their own ABI, permission, state, licensing and latency checks. Loading an existing plugin does not provide source authoring for its original language.

## Migration inventory

The Rust library and CLI own this build, playback, inspection, listening and export path. Batch v1, the shared store, CLAP, WAV conversion, Live patches and recording retain their existing contracts. Existing Batch Python processors still require Python and NumPy, as do the Python API, script launcher, custom monitor workers and reference mixer. Python experiment generators and wheel packaging remain optional. There is no automatic translation of arbitrary Python DSP or insertion of these new stages into a Batch v1 node. Preserve legacy projects and their environment. For migration, rebuild a chosen processor from reviewed source, compare it against an authorized reference, then save its versioned Stage alongside the original materials.
