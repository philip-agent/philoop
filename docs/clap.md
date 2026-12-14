# CLAP effects

Use the plugin probe and render worker to load a **trusted native module**.
Direct calls to `airlathe.clap` execute the binary in the caller's address space.
Batch, probes, [monitor inserts](monitor.md) and the direct Python bindings share
one Rust host for the [CLAP 1.x C ABI](https://github.com/free-audio/clap/tree/main/include/clap).
The standalone CLI runs plugin jobs in a separate worker with a deadline.
Use `--memory-mb` to set a memory limit.

## Reproducible local check

Run `cargo test --manifest-path core/Cargo.toml --locked --test native_batch clap_recalls`
from the repository root. With GCC or Clang available, the test builds a gain
fixture in a temporary directory and exercises probes, renders, monitoring and
worker failures in child processes. Run `python -m unittest tests.test_clap -v`
to check the direct Python bindings. To keep the fixture for graph experiments,
build it separately.

```sh
gcc -std=c11 -shared -fPIC -O2 -o gain.clap tests/fixture.clap.c
```

After adding a stereo source named `source`, use this node, substituting the absolute module path. The project must have at least 513 frames.

```json
{
  "op": "plugin",
  "path": "/absolute/path/to/gain.clap",
  "index": 0,
  "inputs": {"audio": "source"},
  "params": {"41": 0.5},
  "automation": {"41": {"mode": "step", "points": [[0, 0.5], [511, 0], [512, 1.5]]}}
}
```

The fixture supports only the subset needed by these tests and one instance per worker.
Do not install it into a system plugin directory. Its single gain parameter has ID 41,
range 0 through 2, and default 1. Frame 511 is muted. Frame 512 begins a gain of 1.5.
The native plugin verifies event sizes, sample positions, cookie pointers, and lifecycle order.

## Reading a probe

- `index` selects one factory descriptor from zero up to `count - 1`. Record its `id`, `version`, and module digest. Probe each desired index separately.
- `params` maps decimal parameter IDs to names, modules, raw CLAP flags, ranges, defaults and current values. Current values can be null when unavailable. Use [plain parameter units](https://github.com/free-audio/clap/blob/main/include/clap/ext/params.h). Use integer values for stepped parameters. The plugin can implement smoothing or block-rate response even when the host supplies an exact sample offset.
- `input_ports` and `output_ports` list channels in [native port order](https://github.com/free-audio/clap/blob/main/include/clap/ext/audio-ports.h). The flat input and output channel counts must match. Concatenate all ports to route auxiliary buses or supply only the first main port to feed silent aux inputs and discard aux outputs. Use Python nodes to stack channels or select a return.
- `state` indicates availability of the [state extension](https://github.com/free-audio/clap/blob/main/include/clap/ext/state.h). For recall, declare a relative `files.state` path to the saved blob. The worker loads it before activation and applies explicit events afterward. It saves a new state after deactivation. The limit is 64 MiB. This is a plugin-defined preset and may omit active voices, delay lines, random seeds or external files.

The adapter accepts a native file, processes planar float32 in blocks up to 512 frames, and returns exactly the input length. Supply silence to render tails. It has no GUI, note events, transport, latency compensation, dynamic restart, output event routing or hard real-time support. Audio thread calls run serially on the [worker main thread](https://github.com/free-audio/clap/blob/main/include/clap/ext/thread-check.h). Plugins requiring additional host extensions or a message loop may fail. Test each binary in isolation.

## Observed behavior

The fixture passes exact float32 comparisons including the last partial block, boundary changes and state recall. A separate multibus test exercised both the main stereo pair and the full 18-channel layout. Some repeated renders differed during startup even with a saved preset. Retain a rendered reference and test cold renders when repeatability matters.
