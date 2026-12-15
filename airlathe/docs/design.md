# Architecture and boundaries

## Execution modes

Batch and Live share Rust signal processing. Batch computes at available speed. Live follows device time, with an independent capture queue. Session playback offers persistent manual, paced and device outputs. No plugin calls, host callbacks, filesystem operations or allocation belong on a device callback. Read [transport](transport.md) and [persistent playback](session.md).

## Language boundary

Use `airlathe_core` directly or call the CLI. [Discovery](../airlathe/capabilities.json) and the [schema](../airlathe/project.schema.json) are compiled into it. Batch owns validation, planning, snapshotting, traversal, statistics and publication. The native jobs API supervises disposable workers for plugins. Rust producers can provide additional offline kernels through `batch::local`. That path runs trusted callbacks in process and requires a trusted absolute `plugin_worker` path to the CLI for native insert jobs. Each insert runs in a separate process. Set `vst3` to the trusted adapter path for that format.

[Processor](processors.md) compilation requires explicit authorization. The optional typed parser and code generator are a separate Rust crate. A reviewed stage is portable across the offline, monitor and session engines. No host code is inferred from an extension. The sandbox refuses external plugins, has no registered kernels and never retries a failed job with host privileges.

The store is independent of the producer. Archive source, declared dependencies, attachments and selection reports. A compiled Rust callback must be available for a fresh kernel render. Approved stages carry their own executable. Native plugin binaries, resources and external settings need separate preservation.
