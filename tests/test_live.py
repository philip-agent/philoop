"""Native Live sessions and Batch patch replay, exclusively with files."""
import json
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

import numpy as np

import airlathe as ep
from airlathe import audio, transport


def level(value, **changes):
    return {"nodes": {"v": dict(op="control", value=value, **changes)}, "outputs": ["v"]}


@unittest.skipUnless(transport.BINARY.is_file(), "build airlathe-audio in release mode")
class LiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.src = self.root / "source.wav"
        self.take = self.root / "dry.wav"
        self.wet = self.root / "wet.wav"
        self.sidecar = self.root / "dry.wav.json"
        self.backing = self.root / "backing.wav"

    def test_irregular_blocks_multichannel_and_batch_replay(self):
        frames = 13037
        x = np.random.default_rng(3).uniform(-.25, .25, (3, frames)).astype("f4")
        audio.write(self.src, x, 48000)
        audio.write(self.backing, x[:1, :301], 48000)
        graph = dict(nodes=dict(
            a=dict(op="input", channel=2), b=dict(op="backing", channel=0),
            sum=dict(op="add", a="a", b="b"), freq=dict(op="control", value=440,
                events=[dict(frame=127, value=220, ramp=129), dict(frame=311, value=330)]),
            tone=dict(op="sine", hz="freq"), am=dict(op="mul", a="tone", b="sum"),
            wet=dict(op="delay", input="am", frames=47, feedback=-.2),
            smooth=dict(op="lowpass", input="wet", hz="freq")),
            outputs=["sum", "smooth"])
        for block in (127, 1024):
            monitor = self.root / f"mix-{block}.wav"
            take = self.root / f"take-{block}.wav"
            report = ep.rehearse(self.src, take, monitor_file=monitor, block=block,
                                 backing=self.backing, graph=graph, taps=["wet", "freq"])
            self.assertTrue(report["complete"])
            self.assertEqual(report["graph"]["blocks"], (frames+block-1)//block)
            self.assertEqual(report["graph"]["nonfinite_frames"], 0)
            self.assertEqual(audio.read(take)[1].tobytes(), x.tobytes())
            mix = audio.read(monitor)[1]
            np.testing.assert_array_equal(mix[0, 301:], x[2, 301:])
            self.assertGreater(np.max(np.abs(mix[1])), .001)
        project = dict(version=1, rate=48000, frames=frames, output="mix", nodes=dict(
            src=dict(op="sample", files={"audio": take.name}),
            backing=dict(op="sample", files={"audio": self.backing.name}),
            mix=dict(op="patch", inputs=dict(input="src", backing="backing"), graph=graph)))
        run = ep.render(project, root=self.root, store=self.root/"store")
        replay = ep.render(run.checkout(self.root/"checkout"), fresh=True, store=self.root/"replay")
        self.assertTrue(replay.verify())
        for result in (audio.read(self.root / "mix-127.wav")[1], run.audio(), replay.audio()):
            self.assertEqual(result.tobytes(), mix.tobytes())

    def test_scheduled_edits_taps_and_crossfade_while_recording(self):
        # Start well ahead of the first edit. The devices and microphone stay closed.
        x = np.linspace(-.25, .25, 48000*6, dtype="f4")
        audio.write(self.src, x, 48000)
        s = ep.rehearse(self.src, self.take, monitor_file=self.wet, graph=level(.125),
                         taps=["v"], wait=False, paced=True, block=127)
        self.addCleanup(s.stop)
        start = s.status()["played_frames"] + 24003
        self.assertEqual(s.set("v", .625, frame=start, ramp=4)["id"], 1)
        with self.assertRaisesRegex(RuntimeError, "nondecreasing"):
            s.set("v", .5, frame=start-1)
        with self.assertRaisesRegex(RuntimeError, "unknown control"):
            s.set("other", 1, frame=start)
        with self.assertRaisesRegex(RuntimeError, "tap"):
            s.replace(ep.describe()["live"]["example"], frame=start)
        # Absolute automation before activation sets the replacement to -.375.
        new = level(.125, events=[dict(frame=4, value=-.375), dict(frame=len(x)-1, value=.75)])
        new["outputs"] = ["v", "v"]  # mono broadcast to explicit stereo, then back again
        self.assertEqual(s.replace(new, frame=start+8, fade=4)["id"], 2)
        with self.assertRaisesRegex(RuntimeError, "pending"):
            s.replace(new, frame=start+10)
        self.assertEqual(s.set("v", .25, frame=start+15)["id"], 3)
        with self.assertRaisesRegex(RuntimeError, "tap"):
            s.read_tap("missing")
        with self.assertRaisesRegex(RuntimeError, "65536"):
            s.read_tap("v", 65537)
        deadline = time.monotonic()+4
        while s.status()["played_frames"] < start + 32:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.01)
        tap = s.read_tap("v", 65536)
        self.assertEqual(len(tap["samples"]), tap["stop"] - tap["start"])
        self.assertEqual(tap["rate"], 48000)
        i = start - tap["start"]
        self.assertGreater(i, 0)
        self.assertEqual(tap["samples"][i:i+4], [.25, .375, .5, .625])
        self.assertEqual(tap["samples"][i+8:i+15], [-.375]*7)
        self.assertEqual(tap["samples"][i+15], .25)
        with self.assertRaisesRegex(RuntimeError, "past"):
            s.set("v", 0., frame=1)
        s.replace(level(-.5), fade=0)
        while s.status()["applied"] != 4:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.005)
        s.set("v", -.25, frame=len(x)-1)  # accepted, but never heard
        report = s.stop(timeout=3)
        self.assertEqual(json.loads(self.sidecar.read_bytes()), report)
        stats = report["graph"]
        self.assertEqual((stats["applied"], stats["queued"], stats["late"]), (4, 5, 0))
        self.assertEqual(stats["replacements"], 2)
        self.assertTrue(report["stopped"])
        self.assertEqual(report["gaps"], [])
        self.assertEqual(audio.read(self.take)[1].tobytes(), x[:report["frames"]].tobytes())
        out = audio.read(self.wet)[1]
        expected = np.full(report["played_frames"], .125, dtype="f4")
        expected[start:start+4] = [.25, .375, .5, .625]
        expected[start+4:start+8] = .625
        expected[start+8:start+12] = [.375, .125, -.125, -.375]
        expected[start+12:start+15] = -.375
        expected[start+15:] = .25
        expected[stats["last_applied_frame"]:] = -.5
        np.testing.assert_array_equal(out, np.tile(expected, (2, 1)))

        # The sidecar is sufficient to recover the played edits and width.
        patch = json.loads(self.sidecar.read_bytes())["graph"]["patch"]
        self.assertEqual([e["frame"] for e in patch["edits"]],
                         [start, start+8, start+15, stats["last_applied_frame"]])
        self.assertEqual(patch["graph"]["outputs"], ["v", "v"])
        self.assertEqual(patch["edits"][1]["graph"]["nodes"]["v"]["events"],
                         [dict(frame=4, value=-.375)])
        project = dict(version=1, rate=48000, frames=out.shape[1], nodes=dict(wet=patch), output="wet")
        path = ep.save(project, self.root/"session.json")
        run = ep.render(path, fresh=True, store=self.root/"store")
        self.assertEqual(run.audio().tobytes(), out.tobytes())
        patch["edits"][1]["fade"] = 0
        clip = run.audition().preview(project, start=start+8, stop=start+9)
        self.assertEqual(clip.audio()[0, 0], -.375)

    def test_invalid_graph_never_starts_capture(self):
        audio.write(self.src, np.ones(50), 48000)
        for graph, taps in [
            ({"nodes": {"v": dict(op="input", channel=1)}, "outputs": ["v"]}, []),
            ({"nodes": {"v": dict(op="abs", input="v")}, "outputs": ["v"]}, []),
            (level(.2, events=[dict(frame=50, value=0)]), []),
            (level(.2), ["v", "v"]), (level(.2), ["missing"])
        ]:
            with self.subTest(graph=graph, taps=taps), self.assertRaises(RuntimeError):
                ep.rehearse(self.src, self.take, monitor_file=self.wet, graph=graph, taps=taps)
            self.assertFalse(any(p.exists() for p in (self.take, self.wet, self.sidecar)))

    def test_numeric_fault_is_visible_and_dry_take_is_unchanged(self):
        x = np.array([.5, 2., .25], dtype="f4")
        audio.write(self.src, x, 48000)
        graph = dict(nodes=dict(a=dict(op="input", channel=0),
                                k=dict(op="control", value=3e38),
                                y=dict(op="mul", a="k", b="a")), outputs=["y"])
        report = ep.rehearse(self.src, self.take, monitor_file=self.wet, graph=graph)
        self.assertEqual(report["graph"]["nonfinite_frames"], 1)
        self.assertTrue(report["complete"])
        np.testing.assert_array_equal(audio.read(self.take)[1][0], x)
        np.testing.assert_array_equal(audio.read(self.wet)[1][0], np.array([1.5e38, 0, .75e38], "f4"))

    def test_cli_synth_without_devices(self):
        audio.write(self.src, np.zeros(101), 48000)
        graph = self.root / "graph.json"
        graph.write_text(json.dumps(ep.describe()["live"]["example"]))
        result = subprocess.run([sys.executable, "-m", "airlathe", "rehearse", self.src, self.take,
                                 "--monitor-file", self.wet, "--graph", graph, "--tap", "wave"],
                                capture_output=True, check=True, timeout=15)
        self.assertEqual(json.loads(result.stdout)["graph"]["taps"], ["wave"])
        self.assertGreater(np.max(audio.read(self.wet)[1]), .04)
