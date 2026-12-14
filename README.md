# Roomful

The output of Roomful is a musical project. The rendered waveform is one expression of that project.

Read [Roomful's philosophy](PHILOSOPHY.md) for how listening and revising shape the music.

Roomful lets a musician check a play order, preview a phrase and play the WAV. Each action goes straight to Endpin. For an open-ended edit, you can save a request and give it to a coding agent of your choice. Both paths use the same project.

## Install

Use Python 3.11 or later in a virtual environment. With trusted sibling checkouts, build Airlathe's Rust runtime and install the three packages from the Roomful directory. Adjust the paths to your checkouts.

```sh
cargo build --manifest-path ../airlathe/core/Cargo.toml --release --locked
python -m pip install -e ../airlathe -e ../endpin -e .
roomful --help
```

You can also use `python -m roomful`. Run `roomful describe` for Endpin's production API.

## Listen to a phrase

For a synthetic song, run `python examples/production.py` in the Endpin checkout. Change to the session directory printed by that example. It contains `second.json` with a region called `answer`.

```sh
roomful route second.json answer answer
roomful preview second.json answer --wav answer.wav
```

The first command lists two visits to the same phrase in project frames. Each interval includes its start and excludes its end. The second command exports just one visit to a new file. **Preview only trusted projects.** Processors and plugins run with your permissions. To inspect an unfamiliar song's declarations first, use `endpin.inspect_project(path)` in Python.

When you want sound, `roomful play answer.wav` uses the default audio output. None of these actions needs an agent.

## Ask for an edit

From the same session directory, save a request beside the project.

```sh
roomful handoff second.json "Try a softer entrance. Keep the original." --region answer --out idea.roomful.json
```

Review the file, then give its path and the approved project to a coding harness such as Codex or Antigravity. The `handoff` command works offline and never launches a harness. A request can contain private information.

To invoke a harness directly, use `roomful ask` with a trusted command that accepts a prompt on standard input. Place `--agent` last, followed by the executable and its arguments. Only do this in a trusted song directory. The harness runs there with its own permissions and may contact a provider or edit files. Review its configuration and access to recordings first.

This local example prints the request without contacting any provider. Replace `python -I ...` with your chosen harness command to delegate the edit.

```sh
roomful ask second.json "Try a softer entrance. Keep the original." --region answer --agent python -I -c "import sys; print(sys.stdin.buffer.read().decode('utf-8'))"
```

Roomful passes the same request as UTF-8 JSON on standard input and leaves the harness output on the terminal. The project never supplies the command. A failed harness returns a nonzero status.

The UTF-8 JSON has version 1, a project filename, Endpin's SHA-256 digest of the project and the literal request. With `--region` it also includes the region name and resolved frame pair. The digest covers only the project JSON. Keep its assets and source files with it. The request is optional and never becomes a dependency of the song.

For example, a harness can inspect the request with this Python code. The musician supplies the project path independently. Treat the request as text and never interpolate it into shell commands.

```python
import json
from pathlib import Path
import endpin as ep

song = Path("second.json")
task = json.loads(Path("idea.roomful.json").read_text(encoding="utf-8"))
report = ep.inspect_project(song)
if (task["version"] != 1 or task["project"] != song.name or
        task["project_sha256"] != report["project_sha256"]):
    raise ValueError("Check the project revision with the musician")
print(task["request"])
print(report)
if "region" in task:
    print(ep.route(ep.load(song), [task["region"]]))
```

After reviewing the inputs, the agent can use Endpin to save an alternate arrangement beside the original. Preview each version with a different WAV name and choose by ear.

## Project boundaries

Endpin owns the score, recording alignment and take selection. Airlathe runs the audio graph, manages devices and stores renders. Roomful calls only Endpin's public API. Scripts that used Roomful 0.1 production functions can switch to `import endpin as rf`. The existing compiled project and its assets stay usable.

See [working on Roomful](AGENTS.md) and [next steps](TASKS.md).

## License

You may use Roomful under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).
