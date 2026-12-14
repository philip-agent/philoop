# Follow structural edits

Use Rust Playback::open or `endpin-native song.sqlite --follow`. Start with a verified fixed project range and expected token. The first window prepares synchronously. A separate thread monitors the head and renders structural replacements including tempo and routing changes. It checks identity, pins, approvals and the head again after preparation. Failure leaves the active samples in memory. Inspect errors and retry after restoring changed files. Reopen on workspace replacement.

~~~json
{"op":"open","expected":"TOKEN","range":[0,32000],"quantum":128,"fade":64}
{"op":"play","repeat":true}
{"op":"pull","frames":1024}
{"op":"seek","frame":512}
{"op":"status"}
{"op":"events"}
{"op":"stop"}
~~~

Reads return up to the requested stereo frames, empty when stopped. Output counts emitted frames across seeks and loops. Prepared changes enter on quantum boundaries with a linear fade of zero or at least two frames. Events distinguish preparation from application. The last 256 events are retained. Use a clocked consumer. A pull proves emission to that consumer only.

The follower keeps complete selected intervals and warms from zero on each structural revision. Memory scales with interval length. Choose a bounded region. For immediate dry auditions, live faders, low-latency seeking or large scores use the [native session](native.md) directly.
