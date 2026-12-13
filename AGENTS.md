# Operating Endpin

Start with [README.md](README.md) and [the processor contract](docs/format.md). This checkout contains a library, CLI and editable projects. The instrument and effect code lives with each project.

* On Windows, use `.\endpin.cmd describe --section api --pretty` and `.\endpin.cmd script path/to/program.py` from the checkout root. Set `ENDPIN_PYTHON` to select a Python executable. Elsewhere use `python -m endpin` and `python` with the package on the import path.
* For a new experiment, copy `examples/pulse` to a new directory or start from `endpin.describe()`. Generate graphs, variants and analyses together in one program. The project format uses absolute integer frames. Audio arrays have shape `(channels, frames)`.
* Use `check` before running a graph. Native modules and Python sources execute with local permissions. Probe only selected trusted modules. The [worker model](docs/design.md) covers crashes, resource limits and replay assumptions.
* Use [plan and preview](docs/incremental.md) for edits. Inspect `describe --section execution`, try `plan PROJECT --start 12000 --stop 24000 --pretty`, and compare excerpts against full output before declaring a Python processor range-capable. For repeated edits to a verified baseline, use `run.audition()`. Store files can share hard links. Always use `checkout` to edit a snapshot.
* Save editable JSON beside its declared assets and code. Reopen a manifest with `open_run`, inspect node arrays, and use `checkout` to recover editable inputs. The store holds immutable snapshots and buffers. Use fresh renders and null tests to check reproducibility.
* Keep personal projects, renders, plugin state, caches and absolute paths out of commits. Review staged files before publishing. Use synthetic inputs for public examples.
* Build with `cargo build --manifest-path core/Cargo.toml --release --locked`. Run `cargo test --manifest-path core/Cargo.toml --locked` and the Python suite. See [transport](docs/transport.md). Use `rehearse` for file-only recording tests. `record` accesses real input and `play` produces sound.
* `.\endpin.cmd script -m unittest discover -v` exercises the runtime. The [validation guide](docs/validation.md) covers optional host checks and regenerating the [full experiment](examples/glass/experiment.py), which overwrites the generated example projects and exports.
