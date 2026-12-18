# Recording, playback and the file clock

Keep `philoop-output` beside the standalone CLI. `describe --section transport` reports discovery. Use `philoop-render rehearse input.wav take.wav --monitor-file wet.wav` to test without a device. `record` opens physical input, `play` and `perform` produce sound. Check device IDs using `devices` before selecting hardware.

## Play order and replay

Save a request like this in a trusted folder.

~~~json
{"action":"session","mode":"rehearse","source":"part.wav","take":"dry.wav",
 "monitor_file":"wet.wav","backing":"bed.wav","route":[[0,4800],[0,4800]],"block":128}
~~~

Review the paths and device access. Inspect `philoop-render digest request.json` and authorize the reviewed request separately with `philoop-render request request.json --authorize DIGEST`. Backing intervals are half-open and concatenate in order. A seek indexes the concatenated route. Send `{"action":"backing_slices","report":REPORT}` with the actual report object to reconstruct applied visits as output start, stop and source offset. A seek after the end can resume the backing. See [graph replay](live.md#reopen-a-spontaneous-performance).

## Rust controller

`batch::session::run(&request)` takes the same fields and an absolute trusted `binary` path to the audio helper. It waits by default. For async use `wait:false` with a unique nonempty `token`. Send that token with `control` set to `running`, `command` (with a `message` object), `stop` or `wait` (optional `timeout` seconds). A wait can return false on timeout. Use `release` when finished. Keep the session in the same process. See [tests](../tests/session.rs) and [file-only overdub](../examples/takes.rs).

## Boundaries and recovery

* The input callback hands interleaved frames to a preallocated, bounded queue before feeding the monitor. The disk thread writes 32-bit float WAV, checkpoints its header about once per second of data and finalizes on stop. `block` and `slots` default to 256 and 128. They set writer storage, not the device buffer size. Short callbacks can use part of a slot. The queue holds at most 16,777,216 samples. Input and output widths are 1–256 channels, subject to device support.
* Each monitor queue uses up to eight slots' worth of frames. A mono input feeds each output. Wider inputs map in channel order up to the output width. Unmapped monitor channels are silent. A backing WAV must match the rate and be mono or match the output width. By default it plays once and pads with silence or ends at the take limit. File inputs are preloaded, with a 512 MiB decoded limit per WAV. Takes must fit a standard RIFF file under 4 GiB.
* A new `take.wav` gets a neighboring `take.wav.json` report. Existing takes, reports and monitor files are protected against overwriting. When `complete` is false, check `stopped`, `stream_error`, `writer_error`, `gaps` and `input_xruns`. A device glitch, such as a capture packet the system dropped, keeps the stream running. The report counts glitches in `input_xruns` and `output_xruns`. An input glitch can lose audio the take cannot place, so it makes `complete` false and [take placement](../../music/docs/alignment.md#inspect-what-was-recorded) gives no clip from that take. Recorded gaps are half-open frame ranges replaced with silence to retain placement. The monitor's overflow and underflow frame counts are independent of disk gaps. A monitor error after startup allows dry capture to finish. On a device failure or writer error, the API raises and names the device's reason when it gives one. Inspect the preserved WAV and report. Unknown persisted frame or gap counts after writer failure are null. A failed start may leave an empty take. File-system failure or abrupt termination can prevent the report or final header update. Preserve any partial file before recovery.
* Playback and capture use independent device streams. Philoop applies no driver latency or clock drift correction. Zero reported gaps establishes queue continuity only. The gain and channel mapping rules above apply to the default monitor. Graphs use explicit channel indices and accept any supported backing width at the session rate.

Use `philoop-render describe --section transport` to inspect compiled
`device_support` and the supported `commands`. A headless build offers only
`rehearse`. The separate `binary_present` flag checks for the sibling helper.
Ship both executables from the same build.

## Native protocol

Other harnesses can run `philoop-output devices` or `philoop-output run` from the release directory. Send one UTF-8 JSON line followed by a newline for `run`. Optionally send another line containing `stop`. [Graph sessions](live.md#native-protocol) can accept additional commands and emit one reply per command. All sessions return a final JSON report on success. Startup and transport errors use standard error and a nonzero status. The process runs with local user permissions. No untrusted project should generate device requests automatically.

~~~json
{"mode":"rehearse","source":"source.wav","take":"dry.wav","monitor_file":"monitor.wav","output_channels":2,"monitor_gain":0.25,"backing_gain":1,"block":256,"slots":128}
~~~

The common fields are `mode`, `output_channels`, `monitor_gain`, `backing_gain`, `block` and `slots`. By default a closed standard input leaves a bounded take running. Set `stop_on_eof` to true to treat it like `stop`, so the take ends with its host. `record` requires `take`, `frames`, `rate` and `channels`, with optional `input_device`, `backing` and `output_device`. `play` requires `backing` and accepts `output_device`. `rehearse` requires `source` and `take` and accepts `paced`, `monitor_file` and `backing`. See [the plan validator](../src/plan.rs) and [the controller](../src/batch/session.rs).
