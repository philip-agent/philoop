import struct
import tempfile
import unittest
from pathlib import Path

from airlathe import midi


def smf(*tracks, division=480):
    data = struct.pack(">4sIHHH", b"MThd", 6, int(len(tracks) > 1), len(tracks), division)
    for track in tracks:
        body = bytes.fromhex(track + " 00 ff 2f 00")
        data += struct.pack(">4sI", b"MTrk", len(body)) + body
    return data


class MidiTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "score.mid"

    def test_tempo_running_status_and_track_order(self):
        self.path.write_bytes(smf(
            "83 60 ff 51 03 0f 42 40",  # 120 → 60 BPM at tick 480
            "00 c1 04 00 05 00 91 3c 64 83 60 3c 00 83 60 d1 32",
            "00 f0 02 01 f7 83 60 e2 00 40 81 70 b2 01 7f",
        ))
        self.assertEqual(midi.read(self.path, 48000), [
            {"frame": 0, "track": 1, "midi": [0xC1, 4]},
            {"frame": 0, "track": 1, "midi": [0xC1, 5]},
            {"frame": 0, "track": 1, "midi": [0x91, 60, 100]},
            {"frame": 24000, "track": 1, "midi": [0x91, 60, 0]},
            {"frame": 24000, "track": 2, "midi": [0xE2, 0, 64]},
            {"frame": 48000, "track": 2, "midi": [0xB2, 1, 127]},
            {"frame": 72000, "track": 1, "midi": [0xD1, 50]},
        ])

    def test_no_per_tick_rounding(self):
        self.path.write_bytes(smf("00 90 40 10" + " 01 40 10" * 480))
        events = midi.read(self.path, 44100)
        self.assertEqual(events[8]["frame"], 368)  # 367.5
        self.assertEqual(events[-1]["frame"], 22050)

    def test_drop_frame_ignores_tempo(self):
        self.path.write_bytes(smf("00 ff 51 03 01 02 03 81 70 80 45 7f", division=0xE308))
        self.assertEqual(midi.read(self.path, 48000)[0]["frame"], 48048)

    def test_exact_roundtrip(self):
        events = [
            {"frame": t, "midi": [0xA5, 59, 32], "track": 3}
            for t in [0, 1, 2, 127, 128, 16384, 16385, 200000001]
        ]
        for rate in (44100, 48000, 88200, 96000, 192000):
            with self.subTest(rate=rate):
                midi.write(self.path, reversed(events), rate)
                self.assertEqual(midi.read(self.path, rate), events)
        midi.write(self.path, [{"frame": 2, "midi": [0xCF, 4]}], 48000)
        self.assertEqual(midi.read(self.path, 48000), [{"frame": 2, "midi": [0xCF, 4], "track": 0}])
        midi.write(self.path, [], 44100)
        self.assertEqual(midi.read(self.path, 44100), [])

    def test_reject_corrupt_files(self):
        valid = smf("00 90 3c 40")
        for data in (valid[:-1], b"garbage", valid[:9] + b"\x02" + valid[10:],
                     smf("", division=0), smf("00 3c 40"), smf("00 90 ff 40"),
                     smf("00 90 40 01 00 ff 01 00 01 40 02"),
                     smf("81 80 80 80 00 90 40 01"), smf("00 ff 51 03 00 00 00")):
            with self.subTest(data=data), self.assertRaises(ValueError):
                self.path.write_bytes(data)
                midi.read(self.path, 48000)

    def test_reject_bad_events_before_writing(self):
        for item in ({}, {"frame": -1}, {"frame": 2**28}, {"track": 65535}, {"midi": []},
                     {"midi": [0x90, 50]}, {"midi": [0x90, 50, 128]}, {"midi": [0xF1, 1]}):
            events = [{"frame": 0, "midi": [0x90, 1, 2], **item}] if item else [{}]
            with self.subTest(item=item), self.assertRaises(ValueError):
                midi.write(self.path, events, 48000)
        self.assertFalse(self.path.exists())
