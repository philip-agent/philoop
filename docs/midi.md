# MIDI files on a sample timeline

`airlathe.midi` reads and writes [Standard MIDI Files](https://midi.org/standard-midi-files) through the [Rust media module](../core/src/batch/media.rs). Supply the same positive integer sample rate as the audio project. Each event carries an absolute zero-based sample frame, a zero-based file track and raw MIDI 1.0 channel message bytes, including status. The low four status bits encode the channel independently of the track.

```python
from airlathe import midi

rate = 48000
events = midi.read("source.mid", rate)
for event in events:
    status, *data = event["midi"]
    if status & 15 == 1:
        event["frame"] += 17  # move all of channel 2, including controllers
    if status >> 4 == 9 and data[1] > 0:
        event["midi"][2] = max(1, round(data[1] * 0.8))
midi.write("variation.mid", events, rate)
```

* **Import** accepts format 0 and synchronous format 1 with running status. It integrates the tempo map from 120 BPM by default, rounding absolute times to the nearest frame with ties up. SMPTE timing uses the header clock, including 30000/1001 fps for the drop-frame code. Order is by tick, then track, then file order. Note-on with zero velocity stays encoded as received.
* **Export** accepts any iterable of event dictionaries. Omit `track` to use track 0. One track produces format 0, multiple tracks produce format 1 with empty tracks for gaps. Equal-frame input order is stable within each track. Export uses a constant tempo and chooses a tick duration at most one sample. This preserves frame positions on reimport at the same rate, including 44.1, 48, 96 and 192 kHz. Another sequencer may quantize these high-resolution files. Gaps larger than the four-byte MIDI delta limit raise `ValueError`.
* **Scope** is the channel event timeline. Save the original asset to retain metrical structure, tempo edits, trailing silence, track names, markers and SysEx. Import skips non-tempo metadata and SysEx. Malformed timing, invalid messages and asynchronous format 2 raise `ValueError`.
