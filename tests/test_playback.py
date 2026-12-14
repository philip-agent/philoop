"""Independent agent authoring, public playback control and offline eligibility."""
import struct
import tempfile
import unittest
from pathlib import Path

import numpy as np

import airlathe as ep
from airlathe import audio


class PlaybackTests(unittest.TestCase):
    def test_half_speed_offset_and_fades_keep_the_project_span(self):
        with tempfile.TemporaryDirectory() as tmp, ep.Playback(block=7) as player:
            path = Path(tmp) / "source.wav"
            audio.write(path, np.arange(1, 9) / 16, 48000)
            self.assertEqual(player.wav(1, path), 8)
            hit = dict(id=1, bus=1, media=1, start=2, stop=14, offset=2,
                       speed=.5, fade_in=3, fade_out=3)
            player.submit(0, 1, [dict(bus=dict(id=1)), dict(put=hit)])
            player.play(0, [[0, 16]], repeat=True)
            expected = np.array([0, 0, 0, 1.75, 4, 4.5, 5, 5.5, 6, 6.5,
                                 7, 7.5, 4, 0, 0, 0]) / 16
            np.testing.assert_array_equal(player.pull(16), [expected, expected])
            player.play(0, [[0, 16]], frame=7)
            np.testing.assert_array_equal(player.pull(9), [expected[7:]] * 2)
            audio.write(path, np.arange(1, 9) / 16, 24000)
            self.assertEqual(player.wav(2, path), 8)
            self.assertEqual(player.media_duration(2), 16)
            player.audition(0, dict(hit, media=2, speed=1.))
            np.testing.assert_array_equal(player.pull(12), [expected[2:14]] * 2)

    def test_streamed_standard_and_known_hound_pcm24_in_32(self):
        frames = 270003
        values = np.resize(np.array([-4194304, 4194304, -1, 1, 8388607, -8388608],
                                    dtype="<i4"), (frames, 2))
        expected = values.T.astype(np.float32) / np.float32(8388608)
        guid = bytes.fromhex("0100000000001000800000aa00389b71")
        fmt = struct.pack("<HHIIHHHHI", 65534, 2, 48000, 384000, 8, 32, 22, 24, 3) + guid

        def write(path, words):
            data = words.astype("<i4").tobytes()
            body = (b"WAVEfmt " + struct.pack("<I", len(fmt)) + fmt
                    + b"data" + struct.pack("<I", len(data)) + data)
            path.write_bytes(b"RIFF" + struct.pack("<I", len(body)) + body)

        with tempfile.TemporaryDirectory() as tmp, ep.Playback(block=128) as player:
            legacy = Path(tmp) / "legacy.wav"
            standard = Path(tmp) / "standard.wav"
            copy = Path(tmp) / "packed.wav"
            write(standard, values << 8)
            write(legacy, values & 0xffffff)
            original = legacy.read_bytes()
            self.assertTrue(audio.info(legacy)["pcm24_in_32"])
            self.assertTrue(audio.info(standard)["pcm24_in_32"])
            with self.assertRaisesRegex(ValueError, "low padding"):
                audio.read(legacy)
            with self.assertRaisesRegex(ValueError, "low padding"):
                player.wav(1, legacy)
            audio.convert_hound_24_in_32(legacy, copy)
            self.assertEqual(legacy.read_bytes(), original)
            self.assertEqual(audio.info(copy)["bytes_per_frame"], 6)
            with self.assertRaises(ValueError):
                audio.convert_hound_24_in_32(legacy, copy)
            for key, path in enumerate((standard, copy), 1):
                np.testing.assert_array_equal(audio.read(path)[1], expected)
                self.assertEqual(player.wav(key, path), frames)
                player.audition(0, dict(id=1, bus=0, media=key, start=0, stop=8195, offset=4095))
                np.testing.assert_array_equal(player.pull(8195), expected[:, 4095:12290])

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
