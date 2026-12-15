# Operating Airlathe

Use the [Roomful workspace](../SESSION.md#integration-build) and its root lock. Commands here assume `airlathe/`. Start with [README.md](README.md) and [the processor contract](docs/format.md). This checkout contains a library, CLI and editable projects. The instrument and effect code lives with each project.

## Developing for increasingly capable agents

Assume the primary operator can write programs, reason about audio and revise its own methods. Design for the next operator to be better at all three. A project should outlive the agent, prompt and software session that made it.

Airlathe owns signal execution, device timing, capture, replay and storage. Endpin is a separate producer library for musical sessions, score compilation, timing estimation and take selection. Roomful provides the human interface and calls Endpin directly or through an agent harness. Keep dependencies one-way. Airlathe must run independently and replay generated graphs without either project installed.

Use `airlathe_core` for runtime imports. Keep the shared store lock and archived sources. Never invoke a host interpreter. The only optional Python input is typed instrument or effect source compiled by the separate Rust tool in `python-compiler`.

* Start with a musical question. Identify the smallest experiment that can answer it, the signals a producer needs to hear, and how to reverse the decision. A request to loop a chorus might need one captured performance, a list of visits and several competing edits. It need not imply a new track type or user interface.
* Keep musical judgment in replaceable programs. Let the producer invent its own notation, arrangement, search, listening tests and ranking criteria. Put shared mechanisms in Airlathe when they enforce timing, isolation, interoperability, reproducibility or a measured performance requirement. Preserve direct access to frames, arrays, events and graphs below every convenience API.
* Keep evidence separate from decisions. Preserve authorized dry sources, intended regions, applied frames, timing uncertainty, rejected alternatives worth revisiting and the code that selects a result. Declare DSP dependencies on their nodes. Use project `attachments` for supporting files such as producer scripts, session reports and reference audio. Metadata alone does not archive them. Respect deletion, privacy and storage constraints. A later agent should be able to try a new estimator or a different musical objective without repeating a performance.
* Prefer small, composable, inspectable contracts. Expose capabilities, resource limits and failures through `describe`, schemas and structured results. Keep supported Rust projects replayable. When changing semantics, test an old project and explain how to migrate or pin the earlier implementation. Avoid baking a particular model's context window, tool syntax, speed or weaknesses into saved state.
* Separate what must happen on time from what can be computed ahead, in parallel or again. Keep allocation, locks, file access, arbitrary host callbacks and plugin calls out of the device callback. Never trade dry capture for monitor quality. Distinguish requested edits from applied edits and project time from device clocks.
* Test agency as well as DSP. Give a fresh operator only saved artifacts and public contracts. Can it inspect a decision, substitute a new strategy, preview one change and reproduce the original? Compare against a fresh render, test interrupted and degraded paths, and measure cost as the number of alternatives grows. Sample equality checks reproduction. Listening and the artist's intent determine musical success.

## Producing with Airlathe

* Build and test as in [validation](docs/validation.md). Run `airlathe describe --section api --pretty` and inspect the schema and transport. Start from `examples/native.json` or a [studio experiment](README.md#try-the-experiments). Use absolute integer frames and planar signals.
* Inspect downloads first. Use a pinned image for isolated previews. Never fall back to trusted execution. Only use trusted native modules. Use `rehearse` for file-only tests. Recording touches real input and playback can produce sound.
* Keep dry sources separate from monitor output. Check applied mappings and gaps, including `backing_slices`. Use `checkout` before changes. Store files can share hard links. Keep manifests with their store. Collection is a dry run unless explicitly applied.
* Inspect `plan` and compare excerpts against fresh renders before declaring range support. Pass the same `--base` to plan, preview and render. Inspect checkpoint resume positions. Keep personal projects, renders, caches, absolute paths and plugin state out of commits.
* Re-run formatting, locked tests, lint and the native audit. Review release contents and all staged files. Use synthetic inputs.

## Review changes

Use a fresh Astra context for each review round. Give the reviewer the original base revision and the entire current changeset, including earlier fixes, committed and pending changes, and new untracked project files. Include tests, benchmarks, build files and documentation in every pass. Resolve actionable findings and verify the fixes. After any edit, even a documentation correction, repeat the full review from the same base in another fresh context. Report a clean review only when a reviewer finds no actionable issues in the complete final version and the reviewed files remain unchanged.
