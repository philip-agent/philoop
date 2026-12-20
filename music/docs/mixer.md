# Stereo score

Tracks are named objects with optional name, gain (linear nonnegative), pan (−1 to 1), mute, solo and ordered lists of instrument and effect IDs. A source can be assigned once. A clip defaults to the implicit backing track. Each track sums sources, applies serial inserts, supplies a pre-fader stereo stem and applies fader controls. Pan attenuates the opposite side. Mute wins over solo.

Like FL Studio's mixer, `backing` is Master and wraps every other track, an insert. The inserts' outputs combine in a deterministic pairwise tree, which joins Master's own sources: the backing, its clips and the channels sent straight to Master. Master's effects and fader then make `score/mix`. A soloed insert silences the other inserts but never Master or what plays straight into it, and Master's own solo silences nothing, since every insert feeds it. A native stem or `score/track/<id>` target renders one track alone, Master too, so Master's own stem leaves out the inserts. In the compiled graph, Master's `score/stem/backing` and `score/track/backing` nodes carry the whole mix, before and after its fader. A Playlist channel adds a stage before its insert, `score/channel/<id>`, with its volume, pan, mute and solo. See [arrangement](arrangement.md#playlist). A playing session meters `score/mix`, each `score/track/<id>` and each `score/channel/<id>`, as FL's Mixer meters and channel lights do. Read them with [levels](native.md#edit-one-object).

~~~json
{"instruments":{"bell":{"op":"stock","params":{"wave":"triangle","gain":0.2,"attack":0.005,"release":0.1}}},"effects":{"trim":{"op":"mix","params":{"audio":0.7}}},"tracks":{"lead":{"instruments":["bell"],"effects":["trim"],"pan":0.2}}}
~~~

Stock wave choices are sine (default), triangle, saw, square and deterministic noise with optional unsigned seed. Attack and release are seconds. Parameters default to the numbers shown above. These simple oscillators are deliberately unfiltered. For custom sound see [authoring](authoring.md).

## Starter v1

The default registry and `philoop_music::starter::registry()` share the [Rust instrument](../src/starter/v1.rs) compiled into Philoop. Archive `starter::SOURCE` under a fresh relative path and include the file's SHA-256 in `files`. The following instrument declaration uses the same delay as the 108 BPM demo at 48 kHz.

~~~json
{"op":"native","source":"Starter.rs","params":{"voice":"Keys","delay":20000}}
~~~

Choose Keys, Pad, Bass or Pluck. Delay is an integer frame count between alternating stereo taps. Bass ignores delay. All assigned instruments must validate, including silent ones. Use `edit` on `["instruments","01","params","voice"]` or `delay` and keep the returned token for selective Undo via `preview_revert` and `revert`.

`describe.starter` lists one SHA-256 for the reviewed LF source. `source` with `expected`, `kind`, `id` and optional history `offset` returns the pinned relative path in `source`, UTF-8 `text` (up to 4 MiB), `source_digest`, `params` and `builtin` (name and version or null). Optional `previous` must match that source digest. Inspection grants no permission. The file name confers no trust. The host never compiles this file. Other native digests require a trusted Rust `Processor` supplied through `Registry::register`, including separate admission of dependencies. Compiled processors reserve `files.kernel` and still require explicit identity approval.

Patch, sample and source-backed instruments, patch, mix and isolated effects, and pinned external plugin declarations have different admission limits. Edit routing and channel-dependent repatches together. A playable check verifies the manual path. Use independent Batch for plugins or custom masters.
