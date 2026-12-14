"""Python iterables, metadata and exception types at the MIDI codec boundary."""
import tempfile
import unittest
from pathlib import Path

from airlathe import midi


class MidiTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "score.mid"

    def test_iterable_and_message_types(self):
        events = [
            {"frame": 2, "midi": bytes([0xCF, 4]), "extra": object()},
            {"frame": 2, "midi": (0x90, 60, 64)},
            {"frame": 8, "midi": [0x80, 60, 0], "track": 3},
        ]
        midi.write(self.path, iter(events), 44100)
        self.assertEqual(midi.read(self.path, 44100), [
            {"frame": 2, "midi": [0xCF, 4], "track": 0},
            {"frame": 2, "midi": [0x90, 60, 64], "track": 0},
            {"frame": 8, "midi": [0x80, 60, 0], "track": 3},
        ])

    def test_errors_before_writing(self):
        with self.assertRaises(FileNotFoundError):
            midi.read(self.path, 48000)
        with self.assertRaises(ValueError):
            midi.write(self.path, [], 48000.)
        for item in ({}, {"frame": True}, {"track": object()}, {"midi": "note"},
                     {"midi": [0x90, object(), 2]}, {"midi": [0x90, 1, 128]}):
            events = [{"frame": 0, "midi": [0x90, 1, 2], **item}] if item else [{}]
            with self.subTest(item=item), self.assertRaises(ValueError):
                midi.write(self.path, events, 48000)
        self.assertFalse(self.path.exists())
