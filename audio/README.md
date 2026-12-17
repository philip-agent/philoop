# Philoop audio engine reference

The audio runtime executes graphs, drives device clocks and handles capture, replay and storage. Use the same runtime from the desktop, agent, Rust experiments or the render CLI.

## Start from a checkout

Follow the [Philoop build](../README.md#build-and-open). Run commands in this reference and its guides from `audio/` unless specified otherwise. Linux device builds need ALSA development headers.

For files only, add `--no-default-features --target-dir ../target/file-only` to the build below and run the binaries from `../target/file-only/release`. This keeps desktop playback available. If you copy the `build` command from `describe --section transport`, run it from the Philoop workspace root, one level above `audio/`.

~~~sh
cargo build --locked --release --bins
../target/release/philoop-render describe --section api --pretty
../target/release/philoop-render inspect examples/native.json
../target/release/philoop-render plan examples/native.json --start 12000 --stop 24000 --pretty
../target/release/philoop-render render examples/native.json --wav new.wav
~~~

On Windows `.\philoop-render.cmd` forwards to the release binary. Distribute `philoop-render` and `philoop-output` together with both licenses. Device builds include the unmodified [audio_thread_priority](https://github.com/padenot/audio_thread_priority) 0.35 crate under the [MPL-2.0](https://mozilla.org/MPL/2.0/). Its source is available from [crates.io](https://crates.io/crates/audio_thread_priority/0.35.1). No compiler or language runtime is needed at playback. Use a new filename for each WAV. The render result gives a manifest for `verify MANIFEST`, `checkout MANIFEST NEW_DIRECTORY`, `export MANIFEST NEW.wav` or `render PROJECT --base MANIFEST`. Keep manifests inside their store. For older Hound recordings check [24-bit packing](docs/session.md#legacy-24-in-32-wav).

* **Batch** runs [projects](docs/format.md) as fast as possible. Mix, resample, process through graphs, archived processors or native effects, [compare revisions](docs/revisions.md), [preview multiple windows](docs/incremental.md) and [manage storage](docs/storage.md). Repeat `--target NODE` for stems. Run independent renders with `batch A.json B.json --jobs 2`.
* **Live** schedules [graphs](docs/live.md) against device time. [Rehearse and replay](docs/transport.md) with synthetic files, then inspect dry and monitor counters independently. A [persistent session](docs/session.md) supports overlapping sources, contextual starts, edits, loop visits and urgent Stop.
* **Authoring** uses `philoop_engine` in Rust or the CLI. Try `describe`, `--help` and `request FILE.json`. The [processor guide](docs/processors.md) covers C, C++, Rust, Faust, Cmajor and optional typed Python DSP. The separate Rust compiler consumes typed source as data. Archived playback needs neither a builder nor an interpreter. For offline work with arbitrary channels, lookahead, [feedback](docs/feedback.md) or [checkpointed blocks](docs/checkpoints.md), register Rust functions via `batch::local::run`.

## Try the experiments

From `audio/` after the build above, use new directories. Each run saves scores, source, manifests, a revision, a timing report and WAVs. The producer checks fresh, cached and preview output. [Glass Orchard](examples/glass/project.json) combines dispersed tines, moving quad reeds, ducking, feedback and convolution. Compare the sparse and woven JSON scores. **Seven Steps Offshore** generates a brush at 24 kHz and uses it in straight and swung arrangements at 48 kHz. Compare the two prints, then inspect the timing in `audio/examples/trial/` in the source checkout. The Live example tests a clocked FM score, monitor replay and an overdub.

~~~sh
cargo build --locked --release --example studio
../target/release/examples/studio examples/pulse/project.json artifacts-pulse
../target/release/examples/studio examples/glass/project.json artifacts-glass
../target/release/examples/studio glass artifacts-variations
../target/release/examples/studio trial artifacts-trial
../target/release/examples/studio live artifacts-live ../target/release/philoop-output 12
../target/release/examples/studio revisit artifacts-grains stereo.wav notes.mid
~~~

Use `studio artifacts-pulse/revision/project.json next-edit` with the same
executable to edit a published revision again. Each revision adds an unused
mix node and checks its fresh render before exposing a writable project.
The `glass` command renders all three scores from the checkout root, measures
the rebalanced print and trims the Orchard revision to a 0.86 peak. Read
`comparison.json` for the shared kick hash and differences between the
sparse and woven mixes.

Use the platform executable suffix for the audio helper. `revisit` takes authorized material and creates alternating reversed grains from [MIDI](docs/midi.md) onsets. Send the resulting mix to [CLAP](docs/clap.md) or [VST3](docs/vst3.md) in a separate sample project. `studio` is a Rust producer for the example kernels. Edit its Rust sources and rebuild when changing algorithms. The generic CLI never compiles project files.

## Trust and verification

Start with `inspect PROJECT` in a trusted checkout. Review all declared inputs. Use a [pinned Linux container](docs/sandbox.md) for isolated previews. Never retry a failed isolated request as trusted. Ordinary rendering, plugins, direct callbacks and explicit compilation retain user permissions. A disposable worker limits crashes and deadlines, without providing filesystem isolation. Only compile reviewed source. Only use independently approved executable identities.

See [validation](docs/validation.md), [architecture](docs/design.md) and [operator guidance](AGENTS.md). Keep original projects, dry takes, references, plugins, manifests and source intact. Edit a checkout and compare fresh output before adopting it.

Dual licensed under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE).
