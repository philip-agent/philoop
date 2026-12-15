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

Use analyze with rate and audio for an array, analyze_wav with a WAV pathname or compare_wav with another path in right. To follow a moved hit, resolve the old and new spans separately, add identical context and compare levels at the same relative offsets. Keep the original sample coordinates. Use the same absolute window for a test of the surrounding phrase.

## Offline graph path

Native render or export with out writes a fresh stereo WAV. Pass region or start and stop for a warmed selection, including as much of the tail as you want inside the project. For independent Batch execution supply **engine**, the path of the matching trusted Airlathe CLI, and **store**, a working directory. Use render for a persistent run manifest or preview for selected graph nodes. Pass optional targets, fresh or a base manifest for reuse. Inputs are verified and staged in a private temporary directory. Custom masters, graph automation and pinned plugins use this route. Executables and plugins are trusted. Keep untrusted files in declaration-only inspection.

`play_graph` returns an independent project and its authorization digest. It expands a compiled instrument into one processor Stage per lane plus a mix, with source, archive and events. Approve exact processor identities before this operation. Running those stages via engine needs stage-enabled Airlathe **both in the library and the executable**. The published pin predates stages. The native session restores them on either build. Stock and registered native instruments need the native path. Use bundle for a separate v1 listening copy alongside editable material. Never discard the source revision.
