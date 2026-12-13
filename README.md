# Endpin

Endpin is a headless music production library and CLI. An agent can record a performance, explain a choice, hand the work to a different producer and compare what each heard. Each revision is an editable score compiled into a playable Airlathe graph, with the evidence behind the decision.

| Project | Responsibility |
| --- | --- |
| Roomful | Human controls, listening and creative requests for a chosen agent harness |
| Endpin | Musical time, arrangement, recording decisions and compilation to audio graphs |
| Airlathe | Audio graphs, processing, device timing, dry capture, replay and storage |

Roomful can call Endpin directly for deterministic actions or hand a creative task to a harness that uses the same public API. Endpin needs neither Roomful nor a running agent. Airlathe can play or render the compiled v1 graph independently with its declared inputs. A custom processor may have its own dependencies.

## Start from a checkout

Use Python 3.11 or later in a virtual environment. The commands assume a trusted Airlathe checkout beside Endpin, a current stable Rust toolchain and a platform linker. On Linux install ALSA development headers for device support.

~~~sh
cargo build --manifest-path ../airlathe/core/Cargo.toml --release --locked
python -m pip install -e ../airlathe -e .
python -m endpin describe --section api --pretty
python -m unittest discover -v
python examples/production.py
~~~

On Windows, the checkout launcher uses the local `.venv` if present. Set `ENDPIN_PYTHON` to select a different environment. Try `.\endpin.cmd describe --pretty` and `.\endpin.cmd script examples/production.py`.

The [first producer](examples/production.py) records three synthetic passes, estimates delay from a guide and picks the pass closest to a target level. It exports that choice and removes the recording workspace. A [second producer](examples/reconsider.py) starts in a new interpreter and chooses the swell closest to a backing accent. It verifies the original audition, both new renders and the recorded monitor. No audio device or agent service is needed.

The command prints a directory under `artifacts/production/`, the pass levels and a render manifest path. Keep the manifest with its `.airlathe` store. The portable inputs and both revisions can move independently of the store. Listen to `first-answer.wav` and `second-answer.wav` at matched levels, then inspect `comparison.json` for the raw difference.

For a full arrangement, run `python examples/song.py`. [Night Crossing](examples/song.py) branches one phrase in a 20-bar instrumental and checks sample equality everywhere else.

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
