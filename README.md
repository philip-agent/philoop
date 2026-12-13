# Endpin

Endpin is a headless music production library and CLI. Compile an editable score, loop a region, align a recording to its backing and compare different selections from the same take. A script or coding agent can work on an entire production without opening an application.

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

The [file-only example](examples/production.py) synthesizes three passes, measures the delay from a guide, selects two different performances and verifies a recovered monitor mix. It prints the new directory under `artifacts/production/`, the three measurements and an Airlathe manifest path. Keep that manifest with its `.airlathe` store. No microphone, network or playback device is needed.

## Revise a phrase

Set `root` to the example directory printed above. The first arrangement keeps the unused passes. Make a different decision without rerecording.

~~~python
from copy import deepcopy
from pathlib import Path
import endpin as ep

root = Path("artifacts/production/REPLACE_WITH_RUN_DIRECTORY")
song = ep.load(root / "first.json")
score = deepcopy(song["metadata"]["arrangement"]["score"])
choices = song["metadata"]["session"]["choices"]
score["clips"]["answer"] = choices[0]
proposal = ep.arrange(song, score)
proposal["metadata"]["selection"] = {"visit": 0}
ep.save(proposal, root / "alternate.json")
start, stop = ep.route(proposal, ["answer"])[0]
ep.preview(proposal, root=root, start=start, stop=stop).export(root / "answer.wav")
~~~

The CLI accepts a score as a separate JSON object. Save the new project beside the backing so relative paths still resolve. Without `--out`, the graph goes to stdout. These commands compile and resolve visits without running any processors.

~~~sh
endpin arrange backing.json score.json --out song.json
endpin route song.json chorus chorus bridge
~~~

Read [the score contract](docs/arrangement.md), [recording alignment](docs/alignment.md) and the [development tasks](TASKS.md). For lower-level calls use `import airlathe as al` and `al.describe()`. Inspect unfamiliar projects first with `ep.inspect_project(path)`. Preview and render can execute Python and native plugins with local permissions. Use Airlathe's sandbox for restricted previews and never fall back to trusted execution after an isolation failure.

## Moving from the earlier checkouts

* The audio runtime previously named Endpin is **Airlathe**. Change engine imports to `import airlathe as al`, use `python -m airlathe` for engine commands, and build the Rust core in that checkout. The old runtime remains available at Git revision `8f57bfc`. Keep existing stores in place and pass `store=".endpin"` to Airlathe when working in one.
* The production API previously in Roomful is **Endpin 0.2**. Change score, calibration and take-selection imports to `import endpin as ep`. Existing v1 graphs and `metadata.arrangement` keep their meaning. Recompile with `ep.arrange` after changing the score. Check out a writable copy of a snapshot before revising it.
* For direct use by Roomful and scripts, Endpin also exposes Airlathe's public `load`, `save`, `validate`, `inspect_project`, `preview`, `render`, `play`, `record` and `rehearse` functions. Audio storage, scheduling and device access stay in Airlathe.

## License

You may use Endpin under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).
