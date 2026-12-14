# Stereo score

Tracks are named objects with optional name, gain (linear nonnegative), pan (−1 to 1), mute, solo and ordered lists of instrument and effect IDs. A source can be assigned once. A clip defaults to the implicit backing track. Each track sums sources, applies serial inserts, supplies a pre-fader stereo stem and applies fader controls. Pan attenuates the opposite side. Mute wins over solo. Tracks combine in a deterministic pairwise tree.

~~~json
{"instruments":{"bell":{"op":"stock","params":{"wave":"triangle","gain":0.2,"attack":0.005,"release":0.1}}},"effects":{"trim":{"op":"mix","params":{"audio":0.7}}},"tracks":{"lead":{"instruments":["bell"],"effects":["trim"],"pan":0.2}}}
~~~

Stock wave choices are sine (default), triangle, saw, square and deterministic noise with optional unsigned seed. Attack and release are seconds. Parameters default to the numbers shown above. These simple oscillators are deliberately unfiltered. For custom sound see [authoring](authoring.md). A trusted Rust host can use `{"op":"native","source":"Starter.rs","params":{}}` with a pinned relative source and an explicitly registered `Processor`. Endpin never compiles that file. Register its SHA-256 through Registry::register. The host must supply the implementation, including separate admission of dependencies. The compiled node reserves files.kernel.

Patch, sample and source-backed instruments, patch, mix and isolated effects, and pinned external plugin declarations have different admission limits. Edit routing and channel-dependent repatches together. A playable check verifies the manual path. Use independent Batch for plugins or custom masters.
