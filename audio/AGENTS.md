# Operating Philoop

Use the [Philoop workspace](../docs/testing.md#integration-build) and its root lock. Commands here assume `audio/`. Start with [README.md](README.md) and [the processor contract](docs/format.md). This checkout contains a library, CLI and editable projects. The instrument and effect code lives with each project.

Follow the [shared editing, verification and review guidance](../AGENTS.md).

## Producing with Philoop

* Build and test as in [validation](docs/validation.md). Run `philoop-render describe --section api --pretty` and inspect the schema and transport. Start from `examples/native.json` or a [studio experiment](README.md#try-the-experiments). Use absolute integer frames and planar signals.
* Inspect downloads first. Use a pinned image for isolated previews. Never fall back to trusted execution. Only use trusted native modules. Use `rehearse` for file-only tests. Recording touches real input and playback can produce sound.
* Keep dry sources separate from monitor output. Check applied mappings and gaps, including `backing_slices`. Use `checkout` before changes. Store files can share hard links. Keep manifests with their store. Collection is a dry run unless explicitly applied.
* Inspect `plan` and compare excerpts against fresh renders before declaring range support. Pass the same `--base` to plan, preview and render. Inspect checkpoint resume positions. Keep personal projects, renders, caches, absolute paths and plugin state out of commits.
* Re-run formatting, locked tests, lint and the native audit. Review release contents and all staged files. Use synthetic inputs.
