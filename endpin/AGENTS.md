# Operating Endpin

Use the [Roomful workspace](../SESSION.md#integration-build) and its root lock. Commands here assume `endpin/`. Start with [README.md](README.md), [the revision contract](docs/revisions.md), [the score contract](docs/arrangement.md) and [capture alignment](docs/alignment.md). Endpin is the headless music production library. The [synthetic session](core/examples/production.rs) is a complete, device-free exercise.

## Developing for increasingly capable agents

Assume the primary operator can write programs, reason about audio and revise its own methods. Design for the next operator to be better at all three. A project should outlive the agent, prompt and software session that made it.

Roomful owns human controls, feedback and handoff to a replaceable agent harness. Both can call Endpin. Endpin owns musical time, scores, arrangement, timing estimation and take selection. Airlathe owns signal execution, device timing, dry capture, replay and storage. Keep the dependency one-way. Use Airlathe's public API. A compiled project must remain playable without Roomful, Endpin or the original agent.

* Start with a musical question. Identify a small experiment, the signals to hear and how to reverse the decision. A loop may need one dry take, several visits and competing edits.
* Keep musical judgment in replaceable programs. Leave notation, search, ranking, listening tests and creative goals open to a better operator. Preserve direct access to the score, frame intervals, graphs, events and arrays. Avoid encoding a model's limits or tool syntax into saved state.
* Give every operator an independent starting point. Identify the exact revision, the alternatives worth retaining and the phrase to hear. An experiment may produce zero, one or many proposals. Preserve the evidence behind each important result so a better operator can replace the method without the earlier conversation.
* Keep direct control available to a musician throughout a session. A fader, a script and an agent should edit the same score by stable IDs. Make operations observable and reversible. Apply related edits together against the version the operator saw. On conflict, inspect what changed and reconsider the proposal. Never silently replace another operator's work.
* Separate a temporary audition from a committed choice. Keep slow work outside a control gesture. A queue acknowledgment says the engine accepted the request. Use the applied frame report and recorded monitor to check what was heard.
* Separate evidence from decisions. Preserve authorized sources, intended visits, applied frame mappings, timing uncertainty, useful alternatives and the code behind a choice. Archive supporting files as project attachments and declare DSP dependencies on their nodes. Metadata alone does not save files. Respect privacy, retention and deletion constraints.
* Separate the agent's lifetime from playback and capture. Keep device clocks and deadlines in Airlathe. Check dry capture, monitor quality and replay independently. Preserve requested edits separately from observed results.
* Prefer small, inspectable contracts. Update `describe`, examples and tests together. Preserve compiled v1 projects and the score digest. Test a previous decision after semantic changes and explain migration or how to pin an earlier build.
* Test whether a fresh operator can inspect a decision, substitute a strategy, audition one change and reproduce the original from saved artifacts. Compare bounded previews against fresh renders. Sample equality checks reproduction. Listening and the artist's intent determine musical success.

## Producing and testing

* Build the locked Rust crate under core. Start with `endpin-native describe`, the production example and the full release tests in README. Run formatting, Clippy and the `endpin_audit` example before publishing.
* Inspect declarations with inspect_json. Verify trusted input hashes and expected revision IDs. Branch into new names. Export selected alternatives and reopen session.json before discarding staging files.
* Use the same expected workspace token throughout a proposal. Never auto-retry a conflict. Follow changes or poll a native Session, inspect peer edits and reconsider. Test selective Undo after reconnecting.
* Compare identical frame intervals and stems. Test raw preview against fresh render and check unchanged regions. Level matching is for listening. Test Stop during preparation independently from emitted-frame continuity.
* Prefer manual output and synthetic file-only rehearsal. Devices need explicit intent. Protect private workspaces, archives, builds and recordings. Only build reviewed isolated source. Typed Python is optional DSP input only.
* Keep score edits reversible, call arrange after changing a graph and preserve generated nodes. Record applied visits, calibration uncertainty and reasons for a punch. See docs for contracts and TASKS.md for future work.

## Review changes

Use a fresh Astra context for each review round. Give the reviewer the original base revision and the entire current changeset, including earlier fixes, committed and pending changes, and new untracked project files. Include tests, benchmarks, build files and documentation in every pass. Resolve actionable findings and verify the fixes. After any edit, even a documentation correction, repeat the full review from the same base in another fresh context. Report a clean review only when a reviewer finds no actionable issues in the complete final version and the reviewed files remain unchanged.
