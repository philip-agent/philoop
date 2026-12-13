# Edit a phrase as notes

A piano roll and a composition program can edit the same `notes` map in a
[track score](mixer.md). Keep each note's key when changing pitch, length,
time or instrument. A replacement voice can reuse the original performance.

In a new trusted folder, save this simple whole-song instrument as
`keys.py`. Airlathe calls `process(c)` with a context containing the
ordered events, frame count and sample rate. Give each note a short
attack and release to soften the transitions.

~~~python
import numpy as np

def process(c):
    output = np.zeros(c.frames)
    stops = {e["note_id"]: e["frame"] for e in c.events
             if e["midi"][0] >> 4 == 8}
    for event in c.events:
        status, pitch, velocity = event["midi"]
        if status >> 4 != 9:
            continue
        start = event["frame"]
        stop = stops.get(event["note_id"], c.frames)
        t = np.arange(stop - start) / c.rate
        envelope = np.minimum(1, 200 * np.minimum(t, t[::-1]))
        hz = 440 * 2 ** ((pitch - 69) / 12)
        output[start:stop] += velocity / 512 * envelope * np.sin(2 * np.pi * hz * t)
    return output
~~~

Run this producer in the same folder. It writes the first and revised
scores, the revised melody as MIDI, and a WAV for listening.

~~~python
from airlathe import midi
import endpin as ep

song = ep.new_song(frames=48000)
score = dict(
    tracks={"melody": {"instruments": ["keys"]}},
    instruments={"keys": {"op": "python", "source": "keys.py"}},
    notes={
        "call": dict(instrument="keys", pitch=60, velocity=80,
                     span=[{"beat": 0}, {"beat": 1}]),
        "answer": dict(instrument="keys", pitch=67, velocity=72,
                       span=[{"beat": 1}, {"beat": 2}]),
    },
)
first = ep.save_revision(ep.arrange(song, score), "first.json")
edit = first.score
edit["notes"]["answer"]["pitch"] = 64
second = first.branch("second.json", score=edit, decision={"intent": "Resolve to E"})
midi.write("answer.mid", ep.note_events(song, edit, "keys"), song["rate"])
second.render().export("answer.wav")
~~~

Each note names a Python instrument,
specifies a MIDI pitch (0–127), attack velocity (1–127) and a
[span](arrangement.md) in frames, beats or a named region. Optional
`channel` (0–15) and `release` velocity (0–127) default to zero.

In the instrument, read `context.events`. Each generated event contains
`frame`, `note_id` and `midi` (a three-byte list). On a shared frame,
existing instrument events keep their order and run first. Generated
note-offs precede note-ons, with ties ordered by note ID. A synthesizer
can key its voices by `note_id` to distinguish overlapping unisons.
Notes extending to the project's exclusive end sound through the final
sample. Airlathe has no event slot at that boundary. The MIDI list from
`ep.note_events` includes the final releases and only the score notes.

## Import a performance

~~~python
events = midi.read("phrase.mid", song["rate"])
part = ep.import_notes(events, "keys", prefix="phrase")
assert part["notes"].keys().isdisjoint(edit["notes"])
edit["notes"].update(part["notes"])
edit["instruments"]["keys"]["events"] = part["other"]
~~~

Use one call per destination instrument. Filter source tracks before
import to keep separate parts. Import pairs note messages by MIDI track,
channel, pitch and optional `note_id`. Note-on with zero velocity releases
a note. Ambiguous overlaps, unmatched releases, missing releases and
zero-length notes raise errors. Other events, including control changes,
are returned separately in input order. Merge those with any existing
instrument events when applicable.

Imported spans are absolute frames. IDs come from explicit `note_id`
values or the supplied prefix and onset order. A standard MIDI file does
not encode Endpin IDs, the original beat expressions or the instrument
program. Keep the original file as an attachment for other interpretations
of timing and voicing. Exporting an overlapping unison to a single MIDI
channel loses its voice identity. Use separate channels when needed.
