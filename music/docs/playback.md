# Follow structural edits

Use Rust Playback::open or `philoop-score song.sqlite --follow`. Start with a verified fixed project range and expected token. The first window prepares synchronously. A separate thread monitors the head and renders structural replacements including tempo and routing changes. It checks identity, pins, approvals and the head again after preparation. Failure leaves the active samples in memory. Inspect errors and retry after restoring changed files. Reopen on workspace replacement.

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

By default the follower keeps complete selected intervals and warms from zero on each structural revision. Memory scales with interval length. For long selections, use Rust `Playback::open_bounded` or include `"bounded":4096` in the open request or `--pcm` plan. The value is a block size from 1 to 1,000,000 frames. Each active, fading or pending revision uses one manual engine with a current block and one block of lookahead. Memory for the score, DSP state and pinned media is separate. The first block prepares synchronously. Sequential blocks continue the same engine. Seeks and loops can require warming from zero for exact effect state. A processor that cannot prepare context can fail such a seek. There is no fallback to rendering the entire selection.

Use `read` or `pull` on a feeder thread that can wait for a block. For deadline-sensitive consumers, `try_read` or `try_pull` returns only ready frames. A short read due to preparation records a `miss` event and increments `status.misses`. The next read starts at the first missing sample. Inspect `playing` and `error` to distinguish a miss, Stop and a fault. The follower monitors structural edits in either mode. For immediate dry auditions and live gestures use the [native session](native.md).
