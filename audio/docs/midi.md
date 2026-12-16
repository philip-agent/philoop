# MIDI files on a sample timeline

Use `philoop-render request FILE` or `batch::run`. Write the JSON below to a request file. The destination must be new.

~~~json
{"action":"media","op":"midi_write","path":"notes.mid","rate":48000,
 "events":[{"frame":0,"track":0,"midi":[144,60,96]},{"frame":24000,"track":0,"midi":[128,60,0]}]}
~~~

Use `midi_read` without `events` to recover the array. See [revisit](../examples/takes.rs).

* **Import** accepts format 0 and synchronous format 1 with running status. It integrates the tempo map from 120 BPM by default, rounding absolute times to the nearest frame with ties up. SMPTE timing uses the header clock, including 30000/1001 fps for the drop-frame code. Order is by tick, then track, then file order. Note-on with zero velocity stays encoded as received.
* **Export** accepts an array of event objects. Omit `track` to use track 0. One track produces format 0, multiple tracks produce format 1 with empty tracks for gaps. Equal-frame input order is stable within each track. Export uses a constant tempo and chooses a tick duration at most one sample. This preserves frame positions on reimport at the same rate, including 44.1, 48, 96 and 192 kHz. Another sequencer may quantize these high-resolution files. Gaps larger than the four-byte MIDI delta limit return an error.
* **Scope** is the channel event timeline. Save the original asset to retain metrical structure, tempo edits, trailing silence, track names, markers and SysEx. Import skips non-tempo metadata and SysEx. Malformed timing, invalid messages and asynchronous format 2 return an error.
