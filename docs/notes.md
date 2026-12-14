# Editable notes and MIDI

Use an instrument ID, pitch 0–127, velocity 1–127 and a span. Optional channel is 0–15 and release velocity 0–127. A generated note carries its stable ID. Releases precede simultaneous retriggers, then literal IDs break ties.

~~~json
{"op":"import_notes","instrument":"bell","prefix":"line","events":[{"frame":0,"midi":[144,60,80]},{"frame":512,"midi":[144,60,0]}]}
~~~

Pair timed events with `import_notes` or pass the file path to `import_midi` with rate, instrument and optional prefix. To select a part before pairing, pass a zero-based `track`, or use Rust `import_midi_track`. Pairing uses track, channel, pitch and optional note_id. Ambiguous overlaps, missing releases, unsorted frames and zero-length notes fail. `read_midi` with rate returns timed channel messages. The file tempo map determines frame times. Other channel messages survive in `other`. Keep the original attachment for tempo metadata, SysEx and other file events.

Merge the returned notes by ID into the score. `midi_track` retains the source file track (0 through 65534), independent of the mixer track. `note_events` takes score, rate, frames and instrument. It restores the file track on both messages and includes releases at the exclusive project end. Send those events and rate to `export_midi` with a new output path. Track defaults to zero. File conversion uses Airlathe. MIDI files do not carry Endpin's literal IDs. Put overlapping equal pitches on separate tracks or channels. Export checks for ambiguities when dropping note IDs. See [musical tests](../core/tests/musical.rs).
