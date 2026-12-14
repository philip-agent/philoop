"""Independent agent authoring, public playback control and offline eligibility."""
import struct
import tempfile
import unittest
from pathlib import Path

import numpy as np

import airlathe as ep
from airlathe import audio


class PlaybackTests(unittest.TestCase):
    def test_double_wav_matches_batch_through_offsets_and_eof(self):
        def write_double(path, samples):
            frames, channels = samples.shape
            width = 8 * channels
            fmt = struct.pack("<HHIIHHH", 3, channels, 48000, 48000 * width, width, 64, 0)
            data = samples.astype("<f8").tobytes()
            body = (b"WAVEfmt " + struct.pack("<I", len(fmt)) + fmt
                    + b"fact" + struct.pack("<II", 4, frames)
                    + b"data" + struct.pack("<I", len(data)) + data)
            path.write_bytes(b"RIFF" + struct.pack("<I", len(body)) + body)

        with tempfile.TemporaryDirectory() as tmp, ep.Playback(block=128) as player:
            path = Path(tmp) / "double.wav"
            for key, (frames, channels) in enumerate(((12000, 1), (270003, 2)), 1):
                samples = np.linspace(-1.25, 1.5, frames * channels).reshape(frames, channels)
                write_double(path, samples)
                original = path.read_bytes()
                rate, offline = audio.read(path)
                self.assertEqual(rate, 48000)
                np.testing.assert_array_equal(offline, samples.T.astype(np.float32))
                self.assertEqual(player.wav(key, path), frames)
                self.assertEqual(path.read_bytes(), original)
                path.unlink()
                offset = 4095
                length = frames - offset + 5
                player.audition(0, dict(id=1, bus=0, media=key, start=7, stop=7 + length,
                                        offset=offset))
                heard = player.pull(length)
                expected = np.broadcast_to(offline[:, offset:], (2, frames - offset))
                np.testing.assert_array_equal(heard[:, :-5], expected)
                np.testing.assert_array_equal(heard[:, -5:], 0)
                self.assertEqual(player.status()["gaps"], 0)

            for bad in (np.nan, np.inf, 1e100):
                samples[-1, -1] = bad
                write_double(path, samples)
                with self.assertRaisesRegex(ValueError, "nonfinite"):
                    player.wav(3, path)
            player.pcm(3, [[1.0], [1.0]])  # Failed reads never bind the ID.

    def test_insert_control_preserves_delay_memory(self):
        graph = dict(nodes={"x": dict(op="input", channel=0),
                            "echo": dict(op="delay", input="x", frames=2),
                            "level": dict(op="control", value=0),
                            "wet": dict(op="mul", a="echo", b="level")},
                     outputs=["wet"])
        with ep.Playback() as player:
            player.pcm(1, [[1, 1], [0, 0]])
            player.submit(0, 1, [dict(bus=dict(id=1)), dict(patch=dict(id=1, graph=graph, frames=4)),
                                 dict(put=dict(id=2, bus=1, media=1, start=0, stop=4)),
                                 dict(control=dict(id=1, name="level", value=1.))])
            player.play(0, [[0, 4]])
            np.testing.assert_array_equal(player.pull(2), 0)
            with self.assertRaisesRegex(ValueError, "unknown insert control"):
                player.submit(1, 2, [dict(bypass=1), dict(control=dict(id=1, name="level", value=0))])
            player.submit(1, 2, [dict(control=dict(id=1, name="level", value=0.5, ramp=2))])
            np.testing.assert_array_equal(player.pull(2), [[.75, .5], [.75, .5]])

    def test_manual_revision_patch_reset_and_latched_stop(self):
        graph = dict(nodes={"x": dict(op="input", channel=0),
                            "echo": dict(op="delay", input="x", frames=2, feedback=0.5)},
                     outputs=["x", "echo"])
        with ep.Playback(block=3) as player:
            player.pcm(7, [[1, 0, 0], [0, 1, 0]])
            hit = dict(id=1, bus=9, media=7, start=0, stop=6)
            player.submit(0, 1, [dict(bus=dict(id=9)), dict(put=hit),
                                 dict(patch=dict(id=9, graph=graph, frames=6))])
            token = player.epoch()
            player.play(token, [[0, 6], [0, 6]])
            np.testing.assert_array_equal(player.pull(2), [[1, 0], [0, 0]])
            player.submit(1, 2, [dict(level=dict(id=9, level=[0.25, 1.]))])
            np.testing.assert_array_equal(player.pull(7), [[0, 0, 0, 0, .25, 0, 0],
                                                           [1, 0, .5, 0, 0, 0, 1]])
            self.assertEqual(player.status()["applied_at"], 2)
            player.stop()
            with self.assertRaisesRegex(ValueError, "stale start"):
                player.play(token, [[0, 6]])
            np.testing.assert_array_equal(player.pull(5), 0)
            player.audition(player.epoch(), hit)
            np.testing.assert_array_equal(player.pull(3), [[1, 0, 0], [0, 1, 0]])
        with self.assertRaisesRegex(RuntimeError, "closed"):
            player.status()

    def test_wav_delay_and_route(self):
        with tempfile.TemporaryDirectory() as tmp, ep.Playback() as player:
            path = Path(tmp) / "dry.wav"
            audio.write(path, np.array([1., 0., 0., 0.]), 48000)
            self.assertEqual(player.wav(1, path), 4)
            player.submit(0, 2, [dict(bus=dict(id=1)),
                                 dict(put=dict(id=1, bus=1, media=1, start=0, stop=4)),
                                 dict(delay=dict(id=1, taps=[[2, [0., .25]]], end=4))])
            player.play(0, [[0, 1], [1, 4]], repeat=True)
            np.testing.assert_array_equal(player.pull(4), [[1., 0., 0., 0.], [1., 0., .25, 0.]])
            player.set_repeat(0, False)
            player.pull(4)
            self.assertFalse(player.status()["playing"])

    def test_whole_timeline_python_survives_playback_rejection(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            store = root / "store"
            source = root / "reverse.py"
            source.write_text("import numpy as np\ndef process(c):\n"
                              "    return c.params['gain'] * np.arange(c.frames)[::-1]\n")
            node = dict(op="python", source=source.name, params=dict(gain=0.25))
            project = dict(version=1, rate=48000, frames=17, output="wet", nodes=dict(wet=node))
            path = root / "project.json"
            ep.save(project, path)
            first = ep.render(path, store=store, fresh=True)
            node["params"]["gain"] = 0.75
            ep.save(project, path)
            second = ep.render(ep.load(path), root=root, store=store)
            original = source.read_bytes(), path.read_bytes()
            with ep.Playback() as player:
                with self.assertRaisesRegex(ValueError, "unknown variant"):
                    player.submit(0, 1, [dict(python=node)])
                self.assertEqual(player.status()["revision"], 0)
            self.assertEqual((source.read_bytes(), path.read_bytes()), original)
            source.write_text("raise RuntimeError('unrelated later edit')\n")
            for run, gain in [(first, 0.25), (second, 0.75)]:
                opened = ep.open_run(run.path)
                self.assertTrue(opened.verify())
                fresh = ep.render(opened.project, store=store, fresh=True)
                np.testing.assert_array_equal(fresh.audio(), [np.arange(17)[::-1] * gain])
                np.testing.assert_array_equal(opened.audio(), fresh.audio())
