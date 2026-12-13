"""Score notes survive tempo changes, MIDI interchange, and independent replay."""

import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

import numpy as np

import airlathe as al
from airlathe import audio, midi
import endpin as ep
from endpin.notes import import_notes, note_events


class NoteTests(unittest.TestCase):
    def setUp(self):
        self.song = dict(version=1, frames=8000, rate=8000, output="bed",
                         nodes={"bed": dict(op="sample", files={"audio": "bed.wav"})})
        self.raw = [dict(frame=4000, midi=[0xB0, 64, 0]), dict(frame=4000, color="blue")]
        self.score = dict(
            tracks={"melody": dict(instruments=["keys"])},
            instruments={"keys": dict(op="python", source="synth.py", events=self.raw)},
            regions={"pickup": [0, {"beat": 1}]},
            notes={
                "z": dict(instrument="keys", pitch=60, velocity=64, span="pickup"),
                "a": dict(instrument="keys", pitch=60, velocity=32, span=[{"beat": 1}, 8000]),
                "b": dict(instrument="keys", pitch=67, velocity=16, channel=15, release=80,
                          span=[4000, 6000]),
            })

    def test_boundaries_and_deterministic_order_after_tempo_edit(self):
        expected = [
            dict(frame=0, midi=[144, 60, 64], note_id="z"),
            dict(frame=4000, midi=[128, 60, 0], note_id="z"),
            dict(frame=4000, midi=[144, 60, 32], note_id="a"),
            dict(frame=4000, midi=[159, 67, 16], note_id="b"),
            dict(frame=6000, midi=[143, 67, 80], note_id="b"),
            dict(frame=8000, midi=[128, 60, 0], note_id="a"),
        ]
        self.assertEqual(note_events(self.song, self.score, "keys"), expected)
        before = deepcopy(self.score)
        graph = ep.arrange(self.song, self.score)
        self.assertEqual(self.score, before)
        events = graph["nodes"]["score/instrument/keys"]["events"]
        self.assertEqual(events, expected[:1] + self.raw + expected[1:-1])
        self.score["tempo"] = [[0, 240]]
        self.score["notes"] = dict(reversed(list(self.score["notes"].items())))
        for item in expected[1:3]:
            item["frame"] = 2000
        self.assertEqual(note_events(self.song, self.score, "keys"), expected)

    def test_actual_midi_round_trip_and_ids(self):
        events = note_events(self.song, self.score, "keys")
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "score.mid"
            midi.write(path, events, self.song["rate"])
            loaded = midi.read(path, self.song["rate"])
        imported = import_notes(loaded, "keys", prefix="line")
        self.assertEqual(imported["other"], [])
        self.assertEqual(imported["notes"]["line-1"]["span"], [0, 4000])
        converted = note_events(self.song, dict(self.score, notes=imported["notes"]), "keys")
        self.assertEqual([(e["frame"], e["midi"]) for e in converted],
                         [(e["frame"], e["midi"]) for e in events])
        # Keep control and other event payloads and interpret note-on zero as off.
        events[-1]["midi"][0] = 0x90
        imported = import_notes(events[:1] + self.raw + events[1:], "keys")
        self.assertEqual(set(imported["notes"]), {"z", "a", "b"})
        self.assertEqual(imported["other"], self.raw)
        self.assertEqual(imported["notes"]["b"]["release"], 80)

    def test_replay_and_edit_one_voice(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            store = root / "cache"
            audio.write(root / "bed.wav", np.zeros(8000), 8000)
            (root / "synth.py").write_text("""
import numpy as np
def process(c):
    out = np.zeros(c.frames)
    active = {}
    for event in c.events:
        if "note_id" in event:
            active[event["note_id"]] = event["midi"][2] / 128 if event["midi"][0] >> 4 == 9 else 0
            out[event["frame"]:] = sum(active.values())
    return out
""", encoding="utf-8")
            first = ep.save_revision(ep.arrange(self.song, self.score), root / "first.json")
            raw = np.array(al.render(first.path, fresh=True, store=store).audio())
            expected = np.full((2, 8000), .5)
            expected[:, 4000:] = .25
            expected[:, 4000:6000] += .125
            np.testing.assert_array_equal(raw, expected)
            edit = first.score
            del edit["notes"]["b"]
            second = first.branch(root / "second.json", score=edit)
            expected[:, 4000:6000] -= .125
            np.testing.assert_array_equal(second.render(store=store, fresh=True).audio(), expected)
            np.testing.assert_array_equal(second.preview([3900, 6100], store=store).audio(),
                                          expected[:, 3900:6100])

    def test_reject_ambiguous_or_invalid_input(self):
        on = dict(frame=2, midi=[0x90, 60, 90])
        off = dict(frame=3, midi=[0x80, 60, 0])
        for events in ([on, on, off], [off], [on], [on, dict(off, frame=2)],
                       [on, dict(off, frame=1)], [dict(on, midi=[0x90, 60])],
                       [on, dict(off, track=1)]):
            with self.subTest(events=events), self.assertRaises(ValueError):
                import_notes(events, "keys")
        separate = [on, dict(on, track=1), off, dict(off, track=1)]
        self.assertEqual(len(import_notes(separate, "keys")["notes"]), 2)
        for update in (dict(instrument="ghost"), dict(pitch=128), dict(channel=-1),
                       dict(velocity=0), dict(velocity=True), dict(release=128),
                       dict(span=[0, 8001]), dict(unknown=2)):
            score = deepcopy(self.score)
            score["notes"]["a"].update(update)
            with self.subTest(update=update), self.assertRaises(ValueError):
                ep.arrange(self.song, score)
