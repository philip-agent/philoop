"""Contract tests of the public API, including the real process and object store."""
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

import numpy as np

import airlathe as ep


KEY = """
import numpy as np
def process(c):
    result = np.zeros(c.frames)
    for rank, event in enumerate(c.events, 1):
        result[event["frame"]] = rank * event["value"]
    return result
"""
VOICE = """
def process(c):
    return c.curve("level") * float(c.files["amplitude"].read_text())
"""
ROUTER = """
import numpy as np
def route(c):
    voice, key = c.inputs["signal"], c.inputs["side"]
    assert not voice.flags.writeable and not key.flags.writeable
    return np.vstack([voice * (1 - key), voice + key, -voice])
"""


def graph():
    return {
        "version": 1, "rate": 48000, "frames": 8, "seed": 42, "output": "master",
        "nodes": {
            "key": {
                "op": "python", "source": "key.py",
                "events": [{"frame": 6, "value": 0.125}, {"frame": 3, "value": 0.5},
                           {"frame": 1, "value": 0.125}, {"frame": 3, "value": 0.25}],
            },
            "voice": {
                "op": "python", "source": "voice.py", "files": {"amplitude": "data/amp"},
                "params": {"level": 99},
                "automation": {"level": {"mode": "step", "points": [[2, 0.25], [5, 0.5]]}},
            },
            "router": {
                "op": "python", "source": "router.py", "function": "route",
                "inputs": {"signal": "voice", "side": "key"},
            },
            "master": {
                "op": "mix", "inputs": {"dry": "voice", "wet": "router"},
                "params": {"dry": 2},
                "automation": {"wet": {"mode": "linear", "points": [[2, 0], [6, 1]]}},
            },
        },
    }


def hits(run):
    return {name for name, meta in run.manifest["nodes"].items() if meta["cached"]}


class GraphTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = self.root / "store"
        self.project = graph()
        (self.root / "data").mkdir()
        for filename, content in (("voice.py", VOICE), ("key.py", KEY),
                                  ("router.py", ROUTER), ("data/amp", "0.5")):
            self.write(filename, content)

    def write(self, filename, content):
        (self.root / filename).write_text(content, encoding="utf-8")

    def render(self, **options):
        return ep.render(self.project, root=self.root, store=self.store, **options)

    def test_exact_routing_ties_and_curves(self):
        run = self.render()
        # Equal-time events retain insertion order. Rank 3 wins at frame 3.
        key = np.array([[0, 0.125, 0, 0.75, 0, 0, 0.5, 0]])
        voice = np.array([[0.125] * 5 + [0.25] * 3])
        routed = np.vstack([voice * (1 - key), voice + key, -voice])
        wet = np.array([0, 0, 0, 0.25, 0.5, 0.75, 1, 1])
        expected = dict(key=key, voice=voice, router=routed, master=2 * voice + wet * routed)
        self.assertEqual(set(expected), set(run.manifest["nodes"]))
        for name, samples in expected.items():
            with self.subTest(node=name):
                signal = run.audio(name)
                self.assertFalse(signal.flags.writeable)
                self.assertEqual(signal.dtype, np.float32)
                np.testing.assert_array_equal(signal, samples)
                self.assertIsNone(run.state(name))
        np.testing.assert_array_equal(run.audio(), expected["master"])

    def test_targets_and_cache_invalidation(self):
        partial = self.render(targets=["voice", "key"])
        self.assertEqual(set(partial.manifest["nodes"]), {"voice", "key"})
        np.testing.assert_array_equal(partial.audio(), partial.audio("voice"))
        with self.assertRaises(KeyError):
            partial.audio("master")
        original = self.render()
        self.assertEqual(hits(original), {"key", "voice"})
        self.assertEqual(hits(self.render()), set(self.project["nodes"]))
        self.write("data/amp", "0.25")
        after_file = self.render()
        self.assertEqual(hits(after_file), {"key"})
        self.write("router.py", ROUTER.replace("return np.vstack", "return 2 * np.vstack"))
        after_code = self.render()
        self.assertEqual(hits(after_code), {"key", "voice"})
        self.project["nodes"]["master"]["automation"]["wet"]["points"][1][1] = 0.25
        after_control = self.render()
        self.assertEqual(hits(after_control), {"key", "voice", "router"})
        revisions = [original, after_file, after_code, after_control]
        self.assertEqual(len({run.project for run in revisions}), 4)
        self.assertEqual(len({run.audio().tobytes() for run in revisions}), 4)

    def test_parallel_branches_share_objects_and_keep_order(self):
        branch = deepcopy(self.project)
        branch["nodes"]["master"]["params"]["dry"] = 0
        a, b, c = ep.batch([self.project, branch, self.project], jobs=3,
                           root=self.root, store=self.store)
        self.assertEqual(len({a.path, b.path, c.path}), 3)
        self.assertEqual(a.project, c.project)
        self.assertNotEqual(a.project, b.project)
        self.assertEqual(self.project, graph())
        np.testing.assert_array_equal(a.audio(), c.audio())
        np.testing.assert_array_equal(a.audio() - b.audio(), np.tile(2 * a.audio("voice"), (3, 1)))
        for node in self.project["nodes"]:
            keys = {run.manifest["nodes"][node]["key"] for run in (a, b, c)}
            self.assertEqual(len(keys), 2 if node == "master" else 1)

    def test_snapshot_and_seed_replay_without_original_inputs(self):
        self.write("texture.py", "def process(c): return c.rng.normal(size=c.frames)")
        nodes = self.project["nodes"]
        nodes["texture"] = {"op": "python", "source": "texture.py"}
        nodes["master"]["inputs"]["noise"] = "texture"
        self.project["metadata"] = {"take": 7, "notes": ["revision A"]}
        path = ep.save(self.project, self.root / "take.json")
        run = ep.render(path, store=self.store)
        self.assertEqual(ep.load(run.project), self.project)
        self.assertEqual(set(run.manifest["files"]), {"key.py", "voice.py", "router.py",
                                                     "texture.py", "data/amp"})
        self.project["seed"] += 1
        self.assertFalse(np.array_equal(self.render().audio("texture"), run.audio("texture")))
        self.write("data/amp", "999")
        self.write("router.py", "raise AssertionError('source changed')")
        reopened = ep.open_run(run.path)
        replay = ep.render(reopened.project, store=self.root / "replay", fresh=True)
        self.assertEqual(replay.manifest["snapshot"], run.manifest["snapshot"])
        self.assertEqual(hits(replay), set())
        for node in nodes:
            np.testing.assert_array_equal(replay.audio(node), reopened.audio(node))

    def test_noncacheable_inputs_propagate_and_fresh_bypasses_all(self):
        self.project["nodes"]["key"]["cache"] = False
        first = self.render()
        second = self.render()
        self.assertEqual(hits(second), {"voice"})
        self.assertEqual(first.project, second.project)
        self.assertEqual(hits(self.render(fresh=True)), set())
        for node in self.project["nodes"]:
            before, after = (r.manifest["nodes"][node] for r in (first, second))
            self.assertEqual(before["sha256"], after["sha256"])
            self.assertEqual(before["key"] == after["key"], node == "voice")

    def test_corrupt_cached_input_rejected_and_fresh_replay_still_works(self):
        run = self.render()
        obj = self.store / "objects" / run.manifest["nodes"]["voice"]["key"]
        with (obj / "audio.npy").open("r+b") as f:
            f.seek(-1, 2)
            old = f.read(1)
            f.seek(-1, 2)
            f.write(bytes([old[0] ^ 1]))
        with self.assertRaisesRegex(ep.WorkerError, "corrupt object"):
            self.render()
        fresh = ep.render(run.project, store=self.store, fresh=True)
        np.testing.assert_array_equal(fresh.audio(), run.audio())

    def test_invalid_graphs_rejected_before_execution(self):
        for node, patch in [
            ("voice", {"inputs": {"loop": "master"}}),
            ("voice", {"inputs": {"bad": "missing"}}),
            ("voice", {"source": "../escape.py"}),
            ("voice", {"events": [{"frame": 8}]}),
            ("voice", {"events": [{"frame": True}]}),
            ("key", {"cache": 1}),
            ("key", {"unexpected": 1}),
            ("master", {"params": {"wet": float("nan")}}),
            ("master", {"automation": {"wet": {"mode": "step", "points": [[0, 0], [0, 2]]}}}),
        ]:
            with self.subTest(node=node, patch=patch):
                self.project = graph()
                self.project["nodes"][node].update(patch)
                with self.assertRaises(ValueError):
                    self.render(targets=["key"])  # Validate unused branches too.
        self.assertFalse(self.store.exists())

    def test_bad_output_does_not_publish_a_run(self):
        for expr in ("[0] * (c.frames - 1)", "[float('nan')] * c.frames", "[1j] * c.frames"):
            self.write("key.py", "def process(c): return " + expr)
            with self.subTest(expr=expr), self.assertRaisesRegex(ep.WorkerError, "node key"):
                self.render()
        self.assertEqual(list((self.store / "runs").glob("*.json")), [])

    def test_worker_exit_timeout_and_recovery(self):
        prior = self.render()
        self.write("router.py", "import os\nos._exit(77)")
        with self.assertRaisesRegex(ep.WorkerError, "node router: worker exit 77"):
            self.render()
        self.write("router.py", "import time\ntime.sleep(30)")
        with self.assertRaisesRegex(ep.WorkerError, "timeout"):
            self.render(timeout=1)
        self.assertEqual(list((self.store / "runs").glob("*.json")), [prior.path])
        self.write("router.py", ROUTER)
        recovered = self.render(fresh=True)
        np.testing.assert_array_equal(ep.open_run(prior.path).audio(), recovered.audio())
