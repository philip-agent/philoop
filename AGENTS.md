# Working on Philoop

Read [PHILOSOPHY.md](PHILOSOPHY.md), [README.md](README.md) and [TASKS.md](TASKS.md). Follow [the workspace guide](SESSION.md#integration-build) and the component guidance under `endpin/` and `airlathe/` when working there. Use the shared root lockfile. Apply all five principles to each change. Check that the musician can inspect and adjust individual choices, hear what each contributes, return to the original and reuse what they learn.

Philoop owns the musician's workflow. Start from the musician's action. A known operation should work directly through the shared editor. An open-ended request can go to a coding harness the musician chooses.

* Use one Philoop project, musical plan and editing service for desktop, CLI and MCP. Keep audio deadlines and trusted execution isolated. Preserve direct access to frames, graphs and source.
* Preserve a file-only path to each action where possible. Preview runs trusted code. Playback produces sound. Never infer permission to access devices, launch a harness or send recordings.
* Keep handoffs optional and readable. Treat fields as data. A consumer should verify the intended project independently before acting. Avoid prompts, agent identities and credentials in the saved song.
* Keep recordings, handoffs, stores, renders, plugin state and machine paths out of Git. Edit a checkout of a snapshot and preserve the original.
* Run `cargo fmt --all --check`, `cargo clippy --release --locked --all-targets -- -D warnings`, `cargo test --release --locked` and `.\audit.ps1` at the checkout root. Keep component-only CI runs too, including file-only builds without device features. Use synthetic files and Manual output. Compare preview audio against a fresh reference render. Run [explicit processor tests](NATIVE.md) only with trusted compilers. Keep Python limited to optional typed DSP sources and compiler diagnostics. Review all files including new ones before publishing.
* For local agents use `philoop-agent` and the [JSON-lines interface](NATIVE.md). Verify the approved workspace independently, check its token and digest and listen before and after the change. Preserve source, controls and note identities. For an unheard or conflicting revision inspect the latest score and ask before replacing another writer's work.
