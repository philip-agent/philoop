# Compare the same phrase

Previews record their first requested target. For each named clip,
`compare_phrases` uses an explicit target, the recorded target, a sole
available target, then `score/mix` in that order. Specify a common target
when comparing the same signal across versions. `analyze` reports
`channel_dc`, `channel_rms` and stereo `lr_cosine` when both channels have energy.

To park an alternative, remove its instrument ID from the track assignment. Its notes, declaration and verified pins stay in the editable revision. Reassign it to hear it again. The native session prepares all assigned instruments including idle ones. Independent Batch playback lowers only the graph reachable from the requested targets (defaulting to the project output). A requested native-only branch still requires native playback. Input verification covers the full revision in either case.

Use a workspace path and expected token or a sealed revision path and expected ID. Native preview warms from frame zero, returns raw frame-major stereo arrays and limits the requested interval to one million frames. Pass authorized identities for isolated processors. Edits in preview are temporary. The following requests use the production example.

~~~json
{"op":"preview","expected":"TOKEN","region":"answer","targets":["score/mix","score/stem/lead","score/track/lead"]}
{"op":"preview","expected":"TOKEN","region":"answer","targets":["score/mix","score/stem/lead"],"edits":[{"path":["notes","n5","pitch"],"value":67}]}
~~~

Add a distinct name to each result. Supply the ordered list as clips to compare_phrases, optionally selecting a common target and setting match to true. Each clip needs rate, start, stop and either targets or audio. Rates, channels and intervals must match. The first clip is the reference. Raw peak and RMS error, exact equality, per-channel RMS and levels stay separate from gain-adjusted listening copies. Matching attenuates to the quietest peak-safe nonsilent RMS. Without matching all versions share one protective gain.

Use `analyze` with `rate` and `audio` for an array, `analyze_wav` with a WAV pathname or `compare_wav` with another path in `right`.

For a moved hit, listen twice. Compare the same absolute interval to hear how the groove changed. Then center each excerpt on its own attack to judge the sound of the hit. Keep the original sample coordinates. Only pass matching intervals to `compare_phrases`. The [editor example](../../docs/editor.md#compare-a-moved-hit) shows both windows.

## Offline graph path

With `philoop-score`, native `render` or `export` writes a stereo WAV at `out`. Supply a `region` or `start` and `stop` for a selection with its preceding effect history. A range can reach past the end of the song to include a tail. Without a range, `render` and `export` cover the whole song. Either way they keep going until the tail fades out. After a range nothing new starts. Pass `"tail":"cut"` to stop exactly at the end or `"tail":"wrap"` for one pass as Repeat plays it, for a loop. To print an isolated part, use `render` with a single entry in `targets`, such as `["score/stem/lead"]`. Use `preview` to inspect several targets together.

For independent Batch execution, supply `engine` (the absolute path to the trusted `philoop-render` executable) and `store` (a working directory). Use `render` for a full project and a persistent run manifest. Use `preview` for a frame range. Pass optional targets, fresh or a base manifest for reuse. Inputs are verified and staged in a private temporary directory. Custom masters, graph automation and pinned plugins use this route. Executables and plugins are trusted. Keep untrusted files in declaration-only inspection.

`play_graph` returns an independent project and its authorization digest. It expands a compiled instrument into one processor Stage per lane plus a mix, with source, archive and events. Approve exact processor identities before this operation. Run these stages with the Philoop library and executable built together in the Philoop workspace. Stock and registered native instruments need the native path. Use [`bundle`](authoring.md#listen-save-and-hand-off) to keep a listening copy and the editable revision together.
