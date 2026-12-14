# Endpin

Endpin is a headless music production library and CLI. An agent can record a performance, explain a choice, hand the work to a different producer and compare what each heard. Each revision keeps the editable score, its compiled graph and the evidence behind the decision.

| Project | Responsibility |
| --- | --- |
| Roomful | Human controls, listening and creative requests for a chosen agent harness |
| Endpin | Musical time, arrangement, recording decisions and compilation to audio graphs |
| Airlathe | Audio graphs, processing, device timing, dry capture, replay and storage |

Roomful can call Endpin directly for deterministic actions or hand a creative task to a harness that uses the same public API. Endpin needs neither Roomful nor a running agent. Airlathe can play or render the compiled v1 graph independently with its declared inputs. A custom processor may have its own dependencies.

## Start with Rust

[Author and verify a song](docs/authoring.md) through the public
`endpin_session` library or `endpin-native` JSON CLI. Create an empty
workspace, compile a reviewed C instrument and Faust effect, edit notes
and controls, listen to a window, undo and export. The manual and paced
engines require no Python, GUI or device. Opening a workspace never builds
or runs its processor sources.

Use C, C++, Rust, Faust, Cmajor or [typed Python](docs/authoring.md#typed-python)
for isolated instruments and effects. The optional Python source compiler
is a separate Rust tool. Approved archived modules play and export without
a compiler or interpreter. Legacy Python scripts remain a separate workflow.

Use [matching local checkouts](docs/native.md#build-from-two-trusted-checkouts)
for this unpublished integration. With the local Cargo override in place,
run the device-free Rust tests from the repository root.

~~~sh
cargo --config .deps/local.toml test --manifest-path core/Cargo.toml --release --locked --test project
~~~

The new processor nodes extend the editable graph. Use `bundle` to publish
a separate Airlathe v1 playback graph alongside the source-backed revision.
Ordinary v1 projects keep their existing format and digest.

## Optional Python workflows

Use Python 3.11 or later in a virtual environment. The commands assume a trusted Airlathe checkout beside Endpin, a current stable Rust toolchain and a platform linker. On Linux install ALSA development headers for device support.

~~~sh
cargo build --manifest-path ../airlathe/core/Cargo.toml --release --locked
python -m pip install -e ../airlathe -e .
python -m endpin describe --section api --pretty
python -m unittest discover -v
python examples/production.py
python examples/hits.py
python examples/shared.py
python examples/continuous.py
python examples/phrase.py
python examples/responsive.py
~~~

On Windows, the checkout launcher uses the local `.venv` if present. Set `ENDPIN_PYTHON` to select a different environment. Try `.\endpin.cmd describe --pretty` and `.\endpin.cmd script examples/production.py`.

The [first producer](examples/production.py) records three synthetic passes, estimates delay from a guide and picks the pass closest to a target level. It exports that choice and removes the recording workspace. A [second producer](examples/reconsider.py) starts in a new interpreter and chooses the swell closest to a backing accent. It verifies the original audition, both new renders and the recorded monitor. No audio device or agent service is needed.

The command prints a directory under `artifacts/production/`, the pass levels and a render manifest path. Keep the manifest with its `.airlathe` store. The portable inputs and both revisions can move independently of the store. Listen to `first-answer.wav` and `second-answer.wav` at matched levels, then inspect `comparison.json` for the raw difference.

For a full arrangement, run `python examples/song.py`. [Night Crossing](examples/song.py) branches one phrase in a 20-bar instrumental and checks sample equality everywhere else.

Would a kick sit better against the bass 20 ms later? Run `python examples/hits.py` to [compare the same moment and the same hit](docs/listening.md#follow-a-kick-across-edits). Listen to the full phrase, mix and isolated tracks across two temporary edits. The example uses files only.

## Share a score during playback

A musician can operate the whole editing session through direct controls. An agent can join later, propose edits and leave while the music continues. Both use the same [workspace](docs/workspace.md), [track mixer](docs/mixer.md) and [editable notes](docs/notes.md).

Try `.\endpin.cmd script examples/shared.py` on Windows. In [the two-client trial](examples/shared.py), a listener lowers the band while another producer changes the melody. Endpin catches a stale proposal. The producer checks the intervening edits and keeps the new balance. Open the printed `comparison.wav` to hear the switch five seconds in. The rehearsal uses files only.

* Use `ep.new_song(frames=...)` for an empty stereo project. Save the starting revision and call `ep.create_workspace` beside it. Separate processes can connect with `ep.Workspace(path)` or `endpin workspace`. To [share with another local account](docs/workspace.md#share-with-another-local-account), use `shared=True` or `workspace create --shared` in a trusted folder.
* Edit clips, notes, tracks, instruments and effects by ID. Apply an entire proposal atomically, follow ordered changes, and undo or redo a gesture. Publish selected states as ordinary playable revisions.
* For [direct fader control](docs/live.md), prepare stems once. Pass `region="chorus"` to `ep.prepare_mix` to pack only that visit and use `mix.route(project, visits)` for bank offsets. A running Airlathe mixer can audition gain, pan, mute and solo without rendering again. Its set of stems stays fixed.

## Keep playing as the arrangement changes

For direct event and fader changes, use the [Rust arrangement
session and optional Python binding](docs/native.md). It shares the score and workspace
with the authoring API. A separate writer saves edits while a device-free
or device sink runs. Admission is explicit and independent of offline rendering.
For a new native workspace, choose `ep.create_workspace(revision, path, schema=2)`.
Before the first native save of an existing schema 1 workspace, review
[input retention and upgrade approval](docs/native.md#recovery-and-compatibility).
Close older clients before upgrading. Opening and auditioning alone leave the database unchanged.

For an interactive host, open one [PlaybackSession](docs/session.md) with the project. It prepares audio around the cursor while stopped, keeps nearby audio in memory and follows workspace edits. Play, Stop, seek and temporary fader changes run without starting a render on the control thread. A cold cursor can still need time to fill. The [six-track benchmark](examples/responsive.py) measures opening separately from 200 warm transport trials and checks the audio against fresh previews.

Use [continuous playback](docs/playback.md) to follow committed edits from any client. One output stream keeps its place while Airlathe prepares new audio for clip moves, notes, tempo, effect changes, undo and redo. The last good mix continues if an edit takes too long or fails. Use trusted workspaces only. Every writer can introduce executable processors.

Run `.\endpin.cmd script examples/continuous.py` for a device-free [performance](examples/continuous.py). The listener hears a bell phrase, then someone moves it forward in the score. The phrase plays again at its new position. An independently playable revision preserves both visits.

To listen through the default output with FFplay installed, open a trusted workspace in one terminal and edit it from another. Substitute the path to your own database.

~~~sh
endpin listen path/to/song.sqlite --loop
~~~

The [listen command](docs/output.md) also supplies raw stereo PCM to a host. A Python client can start `ep.Playback` at a project frame with `position`, request a short first window with `initial_frames` and call `stream.seek(frame)` during playback. The [one-second audition](examples/phrase.py) measures startup, seeks both ways and checks the edited phrase against a fresh preview. Some processors require the full timeline. Set `allow_full=False` to decline that fallback. The amount of audio already buffered by the host affects when you hear a change.

## Revise a phrase

Set `root` to the production directory printed above. Try a third idea using the same recorded evidence. This producer chooses the earliest usable pass. The saved decision identifies that performance even if a later producer reorders the list.

~~~python
from pathlib import Path
import endpin as ep

root = Path("artifacts/production/REPLACE_WITH_RUN_DIRECTORY")
first, second = ep.open_session(root)
passes = first.project["metadata"]["session"]["passes"]
pick = min((p for p in passes if p["clip"]), key=lambda p: p["output"][0])
score = first.score
score["clips"]["answer"] = pick["clip"]
third = first.branch(root / "third.json", score=score,
                     decision={"intent": "Keep the earliest answer", "pass_id": pick["id"]})
print(first.diff(third))
third.preview("answer").export(root / "early.wav")
ep.export_session([first, second, third], root / "three-choices")
~~~

## From a shell

In a trusted project folder, compile a score over a backing graph. Save the proposal beside the backing so relative paths still resolve. These commands do not run processors.

~~~sh
endpin revise backing.json --score score.json --decision intent.json --out song.json
endpin route song.json chorus chorus bridge
endpin inspect song.json
endpin verify song.json
endpin revise song.json --score alternate.json --out proposal.json
endpin diff song.json proposal.json
endpin export song.json proposal.json --out handoff
~~~

`intent.json` is your own JSON object. Use `endpin arrange backing.json score.json` for an ordinary draft on stdout without reading assets. See [revisions and portable sessions](docs/revisions.md), [the score contract](docs/arrangement.md), [recording alignment](docs/alignment.md), [listening comparisons](docs/listening.md) and [development tasks](TASKS.md).

Inspect unfamiliar projects first with `ep.inspect_project(path)` or `ep.inspect_revision(path)`. Verification reads local inputs. Preview and render can execute Python and native plugins with local permissions. Use Airlathe's sandbox for restricted previews and never fall back to trusted execution after an isolation failure.

## Moving from the earlier checkouts

* The audio runtime previously named Endpin is **Airlathe**. Change engine imports to `import airlathe as al`, use `python -m airlathe` for engine commands, and build the Rust core in that checkout. The old runtime remains available at Git revision `8f57bfc`. Keep existing stores in place and pass `store=".endpin"` to Airlathe when working in one.
* The production API previously in Roomful is **Endpin 0.2**. Change score, calibration and take-selection imports to `import endpin as ep`. Existing v1 graphs and `metadata.arrangement` keep their meaning. Recompile with `ep.arrange` after changing the score. Check out a writable copy of a snapshot before revising it.
* Plain Airlathe v1 graphs remain usable. `ep.preview` and `ep.render` additionally check Endpin revisions before invoking Airlathe. For lower-level operations use `import airlathe as al` and `al.describe()`. Audio storage, scheduling and device access stay in Airlathe.

## License

You may use Endpin under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).
