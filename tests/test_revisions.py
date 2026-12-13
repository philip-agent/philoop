"""Committed incremental DSP, shared chunks and execution policy routing."""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import numpy as np

import endpin as ep
from endpin import storage


DSP = """
import numpy as np
def notes(c):
    x = np.arange(c.start, c.stop, dtype="f4") / 512
    for e in c.events:
        x[max(e["frame"]-c.start,0):] += e["value"]
    return x
def delay(c):
    x = np.concatenate((np.frombuffer(c.state,"<f4") if c.state else [0.], c.inputs["x"][0]))
    return x[:-1], np.array(x[-1:],"<f4").tobytes()
def smooth(c):
    x = c.inputs["x"]
    y = x.copy()
    y[:,2:] += .125*x[:,:-2]
    return y
def opaque(c):
    assert isinstance(c.inputs["x"], np.memmap) and c.inputs["x"].mode == "r"
    return np.cumsum(c.inputs["x"], axis=1)
"""


class RevisionTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.store = self.root/"store"
        self.opts = dict(store=self.store, root=self.root)
        (self.root/"notes.py").write_text(DSP)
        def proc(name, src=None, **caps):
            return dict(op="python", source="notes.py", function=name,
                        inputs={"x":src} if src else {}, capabilities=caps)
        self.p = dict(version=1, frames=405, rate=64, output="out", nodes={
            "notes":dict(proc("notes", range=True, event_causal=True),
                         events=[dict(frame=325, value=.25)]),
            "delay":proc("delay", "notes", block=16, lookahead=3, checkpoint_every=2),
            "smooth":proc("smooth", "delay", range=True, history=2),
            "out":dict(op="mix", inputs={"direct":"notes", "delayed":"smooth"})})
        self.edit = deepcopy(self.p)
        self.edit["nodes"]["notes"]["events"][0]["value"] = .5

    def test_committed_suffix_matches_fresh_and_can_resume_another_revision(self):
        base = ep.render(self.p, **self.opts)
        plan = ep.plan(self.edit, base=base, **self.opts)
        run = ep.render(self.edit, base=base.path, **self.opts)
        fresh = ep.render(self.edit, base=base, fresh=True, **self.opts)
        self.assertTrue(run.verify() and base.verify() and fresh.verify())
        for n in self.p["nodes"]:
            info = run.manifest["nodes"][n]
            self.assertEqual(info["resume"], plan["nodes"][n]["resume"])
            self.assertNotIn("resume", fresh.manifest["nodes"][n])
            self.assertEqual(info["sha256"], fresh.manifest["nodes"][n]["sha256"])
            self.assertEqual(run.audio(n).tobytes(), fresh.audio(n).tobytes())
        self.assertEqual(run.manifest["nodes"]["delay"]["resume"]["frame"], 320)
        self.assertEqual(run.manifest["nodes"]["smooth"]["resume"]["frame"], 318)
        for i in range(32, 405, 32):
            self.assertEqual(run.checkpoint("delay",i), fresh.checkpoint("delay",i))
        self.assertLess(run.manifest["storage"]["audio_bytes"], 4*405*4)
        self.assertGreater(run.manifest["storage"]["reused_audio_bytes"], 0)
        # A revision owns every state it needs, including the copied prefix.
        ep.collect(self.store, retire=[base.path, fresh.path], apply=True)
        self.assertTrue(run.verify())
        self.edit["nodes"]["notes"]["events"][0]["frame"] = 252
        later = ep.render(self.edit, base=run, **self.opts)
        self.assertEqual(later.manifest["nodes"]["delay"]["resume"]["frame"], 224)
        self.assertEqual(later.audio().tobytes(), ep.render(self.edit, fresh=True, **self.opts).audio().tobytes())

    def test_pinned_window_and_opaque_processor_contract(self):
        base = ep.render(self.p, **self.opts)
        session = base.audition()
        window = dict(start=63, stop=129)
        part = base.audio(**window)
        self.assertFalse(part.flags.writeable)
        self.assertEqual(part.tobytes(), base.audio()[:,63:129].tobytes())
        self.assertEqual(part.tobytes(), session.preview(self.p, **window).audio().tobytes())
        with self.assertRaises(ValueError):
            base.audio(start=True)
        # An opaque processor still gets a read-only NPY mapping on a warm input.
        self.p["nodes"]["opaque"] = dict(op="python", function="opaque",
                                         source="notes.py", inputs={"x":"out"})
        self.p["output"] = "opaque"
        preview = ep.preview(self.p, **window, **self.opts)
        run = ep.render(self.p, **self.opts)
        self.assertEqual(run.audio(**window).tobytes(), preview.audio().tobytes())
        self.assertEqual(run.manifest["storage"]["scratch_bytes"], 405*4)

    def test_changed_chunk_blocks_commit_and_pinned_reads(self):
        base = ep.render(self.p, **self.opts)
        session = base.audition()
        h = base.manifest["nodes"]["notes"]["chunks"]["hashes"][0]
        chunk = self.store/"chunks"/h
        chunk.write_bytes(bytes(chunk.stat().st_size))
        with self.assertRaisesRegex(ValueError, "corrupt"):
            session.preview(self.p, start=1, stop=15, targets=["notes"])
        with self.assertRaisesRegex(ep.WorkerError, "corrupt"):
            ep.render(self.edit, base=base, **self.opts)
        self.assertEqual(list((self.store/"runs").iterdir()), [base.path])

    def test_unsupported_posix_links_fall_back_to_npy(self):
        import errno
        from endpin import _chunks, engine
        with patch.object(_chunks.os, "name", "posix"), patch.object(
                _chunks.os, "link", side_effect=OSError(errno.EPERM, "links unavailable")):
            with self.assertRaises(_chunks.UnsupportedLinks):
                _chunks._install("src", "dest")
        data = np.ones((2, 405), dtype="<f4")
        folder = self.store/"objects"/("a"*64)
        tmp = folder.parent/"pending"
        tmp.mkdir(parents=True)
        storage_info = dict(audio_bytes=0, state_bytes=0, checkpoint_bytes=0)
        with patch.object(_chunks, "_install", side_effect=_chunks.UnsupportedLinks):
            meta = engine._publish(tmp, folder, data, ep.audio.analyze(data,64), None,
                                   storage_info, None, None)
        self.assertNotIn("chunks", meta)
        self.assertEqual(storage_info["chunk_fallbacks"], 1)
        self.assertEqual(engine._verified(folder), meta)

    def test_modified_old_state_is_rejected_before_copy(self):
        base = ep.render(self.p, **self.opts)
        states = base._object("delay")/"checkpoints.bin"
        states.write_bytes(b"bad!" + states.read_bytes()[4:])
        with self.assertRaisesRegex(ep.WorkerError, "corrupt checkpoint"):
            ep.render(self.edit, base=base, **self.opts)

    def test_relabelled_signal_or_chunk_order_cannot_seed_reuse_or_collection(self):
        run = ep.render(self.p, **self.opts)
        run.manifest["nodes"]["out"] = deepcopy(run.manifest["nodes"]["notes"])
        run.path.write_text(json.dumps(run.manifest))
        with self.assertRaisesRegex(ValueError, "recipe"):
            run.audition()
        with self.assertRaisesRegex(ValueError, "recipe"):
            ep.collect(run.store, apply=True)
        self.assertTrue(run.path.exists())
        keys = run.manifest["nodes"]["notes"]["chunks"]["hashes"]
        keys[0], keys[1] = keys[1], keys[0]
        with self.assertRaisesRegex(ValueError, "metadata"):
            run.audio("notes", start=0, stop=1)

    @unittest.skipUnless(os.name == "nt", "Windows path normalization")
    def test_case_variant_parent_and_relative_retirement_path(self):
        (self.root/"src").mkdir()
        (self.root/"notes.py").rename(self.root/"src"/"notes.py")
        (self.root/"src"/"helper").write_text("data")
        for n in self.p["nodes"].values():
            if n["op"] == "python":
                n.update(source="src/notes.py", files={"helper":"SRC/helper"})
        run = ep.render(self.p, **self.opts)
        self.assertTrue(run.verify())
        self.assertGreater(ep.inventory(run.store)["bytes"], 0)
        ref = self.root/"src"/".."/"store"/"runs"/run.path.name
        self.assertEqual(ep.collect(run.store, retire=ref)["retired"], [run.path.name])

    def test_inspect_rejects_links_and_oversized_projects(self):
        path = ep.save(self.p, self.root/"inspect.json")
        with path.open("ab") as stream:
            stream.truncate(16*1024*1024+1)
        with self.assertRaisesRegex(ValueError, "16 MiB"):
            ep.run(path)
        path.write_text(json.dumps(self.p))
        os.link(path, self.root/"other.json")
        with self.assertRaisesRegex(ValueError, "unlinked"):
            ep.inspect_project(path)

    def test_cross_store_and_untrusted_history_guards(self):
        base = ep.render(self.p, fresh=True, **self.opts)
        other = self.root/"branch"
        with storage.guard(base.store):
            with self.assertRaisesRegex(RuntimeError, "busy"):
                ep.collect(base.store, apply=True)
        run = ep.render(self.edit, store=other, root=self.root, base=base)
        self.assertIn("resume", run.manifest["nodes"]["delay"])
        ep.collect(base.store, retire=[base.path], apply=True)
        self.assertTrue(run.verify())
        self.p["seed"] = 2
        change = ep.render(self.p, base=run, **self.opts)
        self.assertTrue(all("resume" not in n for n in change.manifest["nodes"].values()))

    def test_cli_base_and_retirement_plan(self):
        base = ep.render(self.p, **self.opts)
        path = ep.save(self.edit, self.root/"project.json")
        def cli(*args):
            result = subprocess.check_output([sys.executable, "-m", "endpin", *args,
                                              "--store", self.store], timeout=30)
            return json.loads(result)
        self.assertIn("resume", cli("render",path,"--base",base.path)["nodes"]["delay"])
        self.assertTrue(cli("inventory","--budget-bytes","0")["over_budget_bytes"])
        plan = cli("collect","--retire",base.path)
        self.assertFalse(plan["applied"])
        self.assertTrue(base.verify())

    def test_untrusted_default_reads_only_declarations(self):
        self.p["nodes"]["notes"]["source"] = "missing.py"
        self.p["nodes"]["effect"] = dict(op="plugin", path=str(self.root/"missing.clap"),
                                         inputs={"audio":"notes"})
        path = ep.save(self.p, self.root/"inspect.json")
        with patch("endpin.call", side_effect=AssertionError("executed a worker")):
            report = ep.run(path)
            self.assertFalse(report["executed"])
            self.assertIn("missing.py", report["files"])
            self.assertTrue(any(n["op"] == "plugin" and not n["selected"] for n in report["executable"]))
            self.assertEqual(json.loads(subprocess.check_output(
                [sys.executable, "-m", "endpin", "inspect", path])), report)
            with self.assertRaises(ValueError):
                ep.run(path, policy="unknown")
            with self.assertRaises(ValueError):
                ep.run(path, policy="sandboxed", image="untrusted:latest")
        self.assertFalse(self.store.exists())
        trusted = ep.run(self.edit, policy="trusted", **self.opts)
        self.assertTrue(trusted.verify())
