# Operating Endpin

Start with [README.md](README.md), [the revision contract](docs/revisions.md), [the score contract](docs/arrangement.md) and [capture alignment](docs/alignment.md). Endpin is the headless music production library. The [synthetic session](examples/production.py) is a complete, device-free exercise.

## Developing for increasingly capable agents

Assume the primary operator can write programs, reason about audio and revise its own methods. Design for the next operator to be better at all three. A project should outlive the agent, prompt and software session that made it.

Roomful owns human controls, feedback and handoff to a replaceable agent harness. Both can call Endpin. Endpin owns musical time, scores, arrangement, timing estimation and take selection. Airlathe owns signal execution, device timing, dry capture, replay and storage. Keep the dependency one-way. Use Airlathe's public API. A compiled project must remain playable without Roomful, Endpin or the original agent.

* Start with a musical question. Identify a small experiment, the signals to hear and how to reverse the decision. A loop may need one dry take, several visits and competing edits.
* Keep musical judgment in replaceable programs. Leave notation, search, ranking, listening tests and creative goals open to a better operator. Preserve direct access to the score, frame intervals, graphs, events and arrays. Avoid encoding a model's limits or tool syntax into saved state.
* Give every operator an independent starting point. Identify the exact revision, the alternatives worth retaining and the phrase to hear. An experiment may produce zero, one or many proposals. Preserve the evidence behind each important result so a better operator can replace the method without the earlier conversation.
* Separate evidence from decisions. Preserve authorized sources, intended visits, applied frame mappings, timing uncertainty, useful alternatives and the code behind a choice. Archive supporting files as project attachments and declare DSP dependencies on their nodes. Metadata alone does not save files. Respect privacy, retention and deletion constraints.
* Separate the agent's lifetime from playback and capture. Keep device clocks and deadlines in Airlathe. Check dry capture, monitor quality and replay independently. Preserve requested edits separately from observed results.
* Prefer small, inspectable contracts. Update `describe`, examples and tests together. Preserve compiled v1 projects and the score digest. Test a previous decision after semantic changes and explain migration or how to pin an earlier build.
* Test whether a fresh operator can inspect a decision, substitute a strategy, audition one change and reproduce the original from saved artifacts. Compare bounded previews against fresh renders. Sample equality checks reproduction. Listening and the artist's intent determine musical success.

## Producing and testing

* Install the two local checkouts as described in the README. On Windows use `.\endpin.cmd describe --section api --pretty` and `.\endpin.cmd script examples/production.py`. Elsewhere use `python -m endpin describe` and `python examples/production.py`.
* Use `ep.inspect_revision` for declarations. For a trusted handoff use `ep.open_revision(path, expected=revision_id)`, branch a copy of `revision.score` or `revision.project` under a new filename, then `ep.export_session` to preserve the selected alternatives together. Keep old inputs intact. Never silently substitute a changed recording.
* Compare identical frame windows and requested stems with `ep.compare_phrases`. Level matching is for listening. Test raw preview arrays against fresh renders and check the intervals intended to stay untouched. Run `python examples/song.py` for a full arrangement trial.
* Call `ep.arrange` after score edits. Avoid hand edits to generated `score/` nodes. Save the new graph beside its inputs. Use `ep.route` for visits, `ep.passes` to inspect actual coverage and `ep.punch` for selection. Use `run.checkout` before changing a stored snapshot.
* Inspect downloads first with `ep.inspect_project`. Trusted preview, render and monitor code can access local resources. Use Airlathe's pinned sandbox for restricted previews. Never retry an isolation failure in trusted mode. Use synthetic inputs and file-only `rehearse` by default. Recording accesses real input and playback produces sound.
* Run `python -m unittest discover -v` and the synthetic session. Keep personal projects, recordings, plugin state, stores, absolute paths and build products out of commits. Review staged files before publishing. See [tasks](TASKS.md) for future work.

## Review changes

Use a fresh Astra context for each review round. Give the reviewer the original base revision and the entire current changeset, including earlier fixes, committed and pending changes, and new untracked project files. Include tests, benchmarks, build files and documentation in every pass. Resolve actionable findings and verify the fixes. After any edit, even a documentation correction, repeat the full review from the same base in another fresh context. Report a clean review only when a reviewer finds no actionable issues in the complete final version and the reviewed files remain unchanged.
