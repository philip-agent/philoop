# Stereo score

Tracks are named objects with optional name, gain (linear nonnegative), pan (−1 to 1), mute, solo and ordered lists of instrument and effect IDs. A source can be assigned once. A clip defaults to the implicit backing track. Each track sums sources, applies serial inserts, supplies a pre-fader stereo stem and applies fader controls. Pan attenuates the opposite side. Mute wins over solo.

Like FL Studio's mixer, `backing` is Master and wraps every other track, an insert. The inserts' outputs combine in a deterministic pairwise tree, which joins Master's own sources: the backing, its clips and the channels sent straight to Master. Master's effects and fader then make `score/mix`. A soloed insert silences the other inserts but never Master or what plays straight into it, and Master's own solo silences nothing, since every insert feeds it. A native stem or `score/track/<id>` target renders one track alone, Master too, so Master's own stem leaves out the inserts. In the compiled graph, Master's `score/stem/backing` and `score/track/backing` nodes carry the whole mix, before and after its fader. A Playlist channel adds a stage before its insert, `score/channel/<id>`, with its volume, pan, mute and solo. See [arrangement](arrangement.md#playlist). A playing session meters `score/mix`, each `score/track/<id>` and each `score/channel/<id>`, as FL's Mixer meters and channel lights do. Read them with [levels](native.md#edit-one-object).

~~~json
{"instruments":{"loop":{"op":"sample","files":{"audio":"loop.wav"},"params":{"gain":0.5}}},"effects":{"trim":{"op":"mix","params":{"audio":0.7}}},"tracks":{"lead":{"instruments":["loop"],"effects":["trim"],"pan":0.2}}}
~~~

A sample instrument plays its pinned WAV once from song frame `start`, `offset` frames into the file, at `gain` and `speed`. They default to 0, 0, 1 and 1. Include the file's SHA-256 in `files`. Audio clips place takes in time, and a Playlist Sampler plays its take for each note. For custom sound see [authoring](authoring.md).

## Native instruments

A `native` instrument or effect names a pinned source file. The host supplies a trusted Rust `Processor` for that file's SHA-256 through `Registry::register`, including separate admission of dependencies. Philoop never compiles the file. The file name confers no trust. Playing a routed native instrument without its processor fails. A parked one stays editable.

~~~json
{"op":"native","source":"Keys.rs","params":{"color":0.5}}
~~~

The processor receives the declaration with its params. Assigned instruments must validate, including silent ones. Use `edit` on `["instruments","keys","params","color"]` and keep the returned token for selective Undo via `preview_revert` and `revert`.

`source` with `expected`, `kind`, `id` and optional history `offset` returns the pinned relative path in `source`, UTF-8 `text` (up to 4 MiB), `source_digest` and `params`. Optional `previous` must match that source digest. Inspection grants no permission. Compiled processors reserve `files.kernel` and still require explicit identity approval.

Patch, sample and source-backed instruments, patch, mix and isolated effects, and pinned external plugin declarations have different admission limits. Edit routing and channel-dependent repatches together. A playable check verifies the manual path. Use independent Batch for plugins or custom masters.
