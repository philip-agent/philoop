# Monitor inserts

A [transport request](transport.md) can supply `effects` as an array and `root` as a directory, or `effects` as `{"chain":[...],"root":"..."}`. Each entry is a [plugin](clap.md) node without inputs. Use an absolute CLAP path and pin its hash. The CLI requires authorization of the complete session request. Never use untrusted native modules.

CLAP inserts preserve the layout at their position. The take and
`effects.channels` keep the original input width. Read `effects.wet_channels`
for the width before the graph and `output_channels` for the final monitor
file or device.

Capture runs independently of the worker. Use 512-frame blocks and a nonzero monitor gain or a Live graph. Rehearsal needs a monitor file. Plugins run in a separate process with local permissions. The monitor may lag or fail. Inspect `effects.processed_frames`, `effects.error`, underflow, overflow and dry gaps independently. Never replace a good dry take because monitoring failed. Stop the process if startup fails.

Send `action: "monitor_project"` with `config` from the effects report and `source` naming the relative dry WAV to rebuild the insert chain. For a complete graph performance use [performance replay](live.md#reopen-a-spontaneous-performance). Verify against a file rehearsal. See [plugin failure recovery](../tests/native_batch.rs).
