# Endpin

Endpin is a programmable audio runtime for agents and musicians. Describe a signal graph in JSON, write processors in Python, and run a complete experiment from any shell.

Endpin has two [execution modes](docs/design.md#execution-modes). Both work without a network connection.

* **Live** follows the audio device clock. Play an instrument, process a WAV or monitor a dry recording through a [Rust signal graph](docs/live.md). Schedule controls, replace the graph with a crossfade and read intermediate samples while it runs.
* **Batch** processes audio at the pace the computer allows. Preview a few frames, render one project or compare many variations. Combine the same Rust graph with arbitrary Python processors, samples, mixes and native effects. Rust runs the graph and calls Python for custom processors.

For example, render a backing track in Batch, loop a phrase in Live and record three passes into one dry take. Reconstruct the monitor signal from the session report and the original inputs. A committed render saves the project, declared sources and assets, and a manifest. By default it also preserves intermediate buffers and available plugin state.

## Working with a producer

Endpin runs independently. A producer such as Roomful can translate musical decisions into frame intervals and a [version 1 project](docs/format.md). Roomful provides score editing, capture alignment and take selection in a separate project. You can also generate the graph directly with your own code.

* Send the [transport](docs/transport.md#play-order-and-replay) a finite sequence of backing intervals. Seek, change controls and replace a graph while recording. [Monitor inserts](docs/monitor.md) run trusted causal Python blocks and CLAP effects off the audio thread.
* Inspect the applied frame mapping with `ep.backing_slices(report)`. [Replay the performance](docs/live.md#reopen-a-spontaneous-performance) with `ep.performance_project`. Preserve session reports and producer code as [attachments](docs/format.md#keep-the-producers-work-with-the-project).

**Explore Glass Orchard** · [Graph and events](examples/glass/project.json) · [Instruments](examples/glass/instruments.py) · [Feedback and spatial DSP](examples/glass/space.py) · [Branching experiment](examples/glass/experiment.py)

Read [why the runtime works this way](docs/design.md), [recording and playback](docs/transport.md), [measured results](docs/validation.md) and [the independent producer trial](examples/trial/README.md).

## Start from a checkout

Build once with a current stable Rust toolchain and a platform linker. On Linux install the ALSA development files for devices, or add `--no-default-features` for a headless build.

```sh
cargo build --manifest-path core/Cargo.toml --release --locked
core/target/release/endpin check examples/native.json
core/target/release/endpin plan examples/native.json --start 12000 --stop 24000 --pretty
core/target/release/endpin render examples/native.json --wav tone.wav
```

This standalone binary (Windows `.\core\target\release\endpin.exe`) runs [the example](examples/native.json) without Python or an audio device. It supports samples, mixes, patches and trusted effects. Its JSON result gives the manifest path for `verify MANIFEST`, `export MANIFEST NEW.wav` or a later `render PROJECT --base MANIFEST`. Use new filenames for WAVs. Repeat `--target NODE` to select branches. All declared inputs must exist, even on unselected branches.

**Use the standalone binary only with trusted projects.** The CLI runs plugin jobs in a disposable Rust worker with a 120-second timeout. Use `--timeout SECONDS` to set a worker deadline on any render or preview. The worker has local permissions. For inspection of downloads, the sandbox, memory limits, Python processors or scripting, use the Python interface below.

### Python interface

Use Python 3.11+ in a virtual environment. The package includes the scripting CLI (`python -m endpin`, also installed as `endpin`) and uses NumPy 2.x. Validation and Batch execution require the Rust library. Platform wheels include the library and the Live executable. Building a wheel from source uses Cargo. For an editable checkout, use the release build above and rebuild after changes to Rust.

```sh
python -m pip install -e .
python -m endpin --help
python -m endpin describe --section api --pretty
python -m endpin check examples/glass/project.json
python -m endpin plan examples/pulse/project.json --start 39012 --stop 60678 --pretty
python -m endpin preview examples/pulse/project.json --start 39012 --stop 60678 --wav clip.wav
python -m endpin render examples/glass/project.json --wav glass-orchard.wav
python -m endpin analyze glass-orchard.wav
```

### Opening someone else's project

Start in a trusted checkout, keeping downloads in their own directories. Use `python -m endpin inspect path/to/project.json` or `ep.run(path)` to see declared inputs and executable nodes without opening the referenced files. Review which files the project could read. For a restricted preview, follow the [sandbox setup](docs/sandbox.md) to build and pin a local Linux container image.

| Policy | Python | CLI | Result |
| --- | --- | --- | --- |
| Inspect (default for `ep.run`) | `ep.run(path)` | `endpin inspect PROJECT` | Declaration report |
| Sandboxed | `ep.run(path, policy="sandboxed")` | `endpin sandbox PROJECT` | Ephemeral audio with no host project mounts or external plugins |
| Trusted | `ep.run(path, policy="trusted")` | `endpin render PROJECT` | Committed project and signals |

Existing `render`, `preview`, `batch` and `probe` calls execute trusted code with your file and network permissions. `plan` reads declared files and plugin binaries. Worker crash and memory limits alone do not isolate a download. Sandbox failures never retry through the trusted renderer.

On Windows, `.\endpin.cmd` also runs directly from the checkout. Set `ENDPIN_PYTHON` to select a Python executable or use a local `.venv` with NumPy installed. The experiment regenerates the example JSONs, audio and timing report from the score generator. Copy out your edits before regenerating.

```powershell
.\endpin.cmd render examples/glass/project.json --wav my-mix.wav
.\endpin.cmd script examples/glass/experiment.py
.\endpin.cmd script -m unittest discover -v
```

## Try Live and Batch together

With the checkout built and the Python package on the import path, run

```sh
python -m endpin describe --section execution --pretty
python -m endpin describe --section transport --pretty
python -m endpin describe --section live --pretty
python examples/live_patch.py
python examples/overdub.py
```

Both examples use files only. The [Live example](examples/live_patch.py) builds a stereo FM instrument, ducks its delay sends from a synthetic drum signal and checks every output sample against a Batch render. Find the editable graph, dry take, project and both WAVs under `artifacts/live/`. The [overdub example](examples/overdub.py) demonstrates placement under `artifacts/overdubs/`.

See [Live controls and signal taps](docs/live.md) and [hardware access, privacy and recovery](docs/transport.md). The Python interface supports `ENDPIN_MIX=numpy` as a reference implementation of the mix operation. The rest of the engine still runs in Rust.

## One program can run the whole experiment

Use `ep.render()` for one project or `ep.batch()` to render independent projects in parallel. Both run in Batch mode.

```python
from copy import deepcopy
from pathlib import Path
import endpin as ep
from endpin import audio

root = Path("examples/pulse")
a = ep.load(root / "project.json")
b = deepcopy(a)
b["nodes"]["echo"]["params"]["gain"] = 0.65
x, y = ep.batch([a, b], root=root, jobs=2)
print(audio.compare(x.audio(), y.audio()))
print(audio.analyze(y.audio("voice")[:, :24000], b["rate"]))
y.export("second.wav")
print(y.path, y.project)  # committed run and replayable JSON snapshot
assert audio.compare(y.audio(), ep.render(y.project, fresh=True).audio())["equal"]
```

Use `ep.save(b, root / "variation.json")` to keep a human-editable branch beside the original. Project paths resolve relative to the JSON file. When passing a dict, specify `root` for the same resolution. The default store is `.endpin` under the working directory. Copy a snapshot directory out before editing it. Select one or more signals with `targets=["echo"]` or repeat `--target`. Use `ep.open_run(manifest_path).audio("voice")` or `endpin export RUN.json voice.wav --node voice` to inspect an old signal without re-execution.

Use `endpin verify RUN.json` to check stored signals, state and inputs. `endpin checkout RUN.json my-branch` recovers the editable project into a new directory. Keep native plugins installed separately. Manifests reference the local store. Keep or archive it privately when you need exact historical buffers.

**Sharing projects** · Review code, JSON, asset rights and file paths before publishing. The store can include input recordings, MIDI events, absolute plugin paths, machine details, logs and plugin state. Git ignores `.endpin/`, `artifacts/` and generated trial files. Archiving the whole working directory can still include them.

## Preview an edit

Use [the planner and preview API](docs/incremental.md) to inspect work, audition multiple edits and commit the one you want. A preview returns only the requested interval and leaves the persistent store unchanged.

```python
import endpin as ep

base = ep.render("examples/glass/project.json")
edits = base.audition()  # verify stored inputs and retained objects once
p = ep.load(base.project)
p["nodes"]["print"]["automation"]["out"]["points"][0][1] *= .8
span = dict(start=480000, stop=576000)
print(ep.plan(p, root=base.project.parent, base=base, **span)["totals"])
clip = edits.preview(p, **span)
clip.export("revision.wav")
print(clip.manifest["stats"])
```

For [incremental commits](docs/revisions.md), pass `base=base` to `ep.render` or `--base RUN.json` on the command line. Endpin shares identical one-second chunks of long signals across revisions automatically. Use `run.audio(start=48000, stop=96000)` for bounded reads. A full read of a chunked signal assembles an array in memory.

Set `retain="targets"` to commit only selected signals or `retain="metrics"` to save the editable inputs, hashes and measurements without new persistent signal files. Snapshots can share files through hard links. Use `run.checkout(directory)` before editing any sources. Check [store usage and cleanup](docs/storage.md) with `endpin inventory` and `endpin collect`. The latter previews removal by default.

For effects with long memory, a [block processor](docs/checkpoints.md) can save explicit state. Pass `base=run` to `ep.plan` and `ep.preview` to find and restore a safe boundary before a late edit. The [Glass Orchard example](examples/glass/blocks.py) uses this for convolution, feedback and lookahead ducking. Try `python benchmarks/checkpoints.py --quick` to compare excerpts against fresh renders.

## Write a processor

The minimal processor is a UTF-8 Python file defining `def process(c):` and returning a real NumPy array of shape `(channels, c.frames)` or `(c.frames,)`. Reference it with `{"op":"python","source":"instrument.py"}`. Every input port in `"inputs":{"key":"voice"}` points to a named node. Read it through `c.inputs["key"]`. There is no special distinction between a sidechain, modulator, instrument, effect or analysis signal.

* `c.rate` is in Hz. `c.events` is a stable sorted list of arbitrary JSON objects carrying absolute integer `frame`. Use `endpin.midi.read(path, rate)` for Standard MIDI channel events.
* `c.params` carries arbitrary JSON. `c.curve("gain", 1)` returns an array with a value per frame. Curves override constants and hold endpoints. For example `"automation":{"gain":{"mode":"linear","points":[[0,0],[479,1]]}}`.
* Use `c.rng` for seeded randomness. Declare input files with `"files":{"ir":"room.wav"}` and open `c.files["ir"]`. Use `endpin.audio.read` and `write` for PCM/float WAV. A sample node is `{"op":"sample","files":{"audio":"room.wav"},"params":{"start":10,"offset":0,"speed":1}}`.
* Load a shared helper with `c.module("lib")` after declaring `"files":{"lib":"dsp.py"}`. For cyclic routing use [a delayed feedback network](docs/feedback.md) inside a processor.
* To probe a trusted effect use `ep.probe(absolute_path)`. The corresponding node is `{"op":"plugin","path":"ABSOLUTE_BINARY_PATH","inputs":{"audio":"echo"},"params":{"41":0.5}}`. Replace the example parameter ID with one in the probe. Use step curves. Save `run.state(node)` bytes if available and declare the saved file under `files.state` in a new branch to initialize the effect. Native effects default to uncached. See [CLAP fixture and parameters](docs/clap.md) and [VST3 build](docs/vst3.md).
* All other nodes assume pure deterministic code. Declare every source and data dependency. For live inputs, external state or nondeterministic libraries set `"cache":false`. Use `fresh=True` for a true replay. Compare buffers with a null test.

See the [schema](endpin/project.schema.json), [processor contract](docs/format.md), [MIDI timeline](docs/midi.md), [engine comparison](docs/engines.md), and [agent interfaces and audio input research](docs/agents-research.md).

## License

Copyright 2026 Endpin contributors. Endpin is available under the [Apache License, Version 2.0](LICENSE). External SDKs, plugins and media retain their own licenses. The repository includes the optional native adapter source. See the [VST3 build notes](docs/vst3.md) for SDK licensing details.
