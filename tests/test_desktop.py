"""Black-box workspace and audio checks. No hardware, network or agent service."""

import io
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
import wave
from pathlib import Path
from unittest.mock import MagicMock, patch

import endpin as ep
import numpy as np
import soundfile as sf

import roomful
from roomful.bridge import Bridge
from roomful.project import checkout, export_wav
from roomful.transport import PitchPreview, playhead


class WorkspaceTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.samples = self.root / "guide.wav"
        sf.write(self.samples, np.linspace(0, .5, 48000), 48000)
        base = ep.new_song(frames=48000)
        score = dict(tracks={"backing": dict(name="Guide")}, takes={"a": "guide.wav"},
                     regions={"intro": [0, 12000], "answer": [12000, 48000]},
                     clips={"one": {"span": [0, 24000], "take": "a"}})
        self.source = self.root / "my song.json"
        self.ws = ep.create_workspace(ep.save_revision(ep.arrange(base, score), self.source),
                                      self.root / "music.sqlite")
        self.messages = []
        self.bridge = Bridge(lambda **event: self.messages.append(event))
        self.addCleanup(self.bridge.close)
        self.bridge.load(self.ws)

    def call(self, op, **args):
        self.bridge.handle(dict(op=op, token=self.bridge.song.display["token"], **args))

    def codex(self):
        tools = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        path = tools / ("codex.exe" if os.name == "nt" else "codex")
        path.write_bytes(b"synthetic CLI")
        path.chmod(0o700)
        self.enterContext(patch("roomful.providers.search_paths", return_value=[tools]))
        self.enterContext(patch("roomful.providers.location", return_value=tools / "managed"))
        return dict(provider="codex", entry=str(path), model="gpt-6.3-astra")

    def test_free_time_and_optional_overlapping_sections(self):
        self.call("new", path=self.root / "free.sqlite", bpm=137, seconds=7)
        song = self.bridge.song
        self.assertEqual(song.display["frames"], 7 * 48000)
        self.assertFalse(song.display["regions"])
        spans = [[12003, 15013], [14902, 20170], [20255, 20331]]
        self.call("notes", items=[dict(id="", instrument="01", pitch=60+i, velocity=91, span=span)
                                  for i, span in enumerate(spans)])
        start = song.view["score"]["notes"]
        self.assertCountEqual([n["span"] for n in start.values()], spans)
        self.call("notes", items=[dict(id=k, pitch=n["pitch"], velocity=72, move=True,
                                       span=[x+1 for x in n["span"]]) for k, n in start.items()])
        for key, n in song.view["score"]["notes"].items():
            self.assertEqual(n["span"], [x+1 for x in start[key]["span"]])
        self.call("undo")
        self.assertEqual(song.view["score"]["notes"], start)
        self.call("section", name="Lift", span=[12004, 15000])
        self.call("section", name="Tail", span=[14001, 22000])
        self.assertEqual(song.order(["Tail", "Lift"]), [[14001, 22000], [12004, 15000]])
        self.call("section", name="Tail", remove=True)
        self.assertEqual(song.view["score"]["notes"], start)
        self.assertEqual(song.order([[11999, 18107]]), [[11999, 18107]])
        self.call("undo")
        self.assertEqual(song.order(["Tail"]), [[14001, 22000]])

    def test_take_shares_sources_but_keeps_independent_score(self):
        self.call("clip", id="one", start=13)
        token = self.ws.current_token()
        take = self.root / "second.sqlite"
        self.call("fork", path=take)
        song = self.bridge.song
        self.assertEqual(song.ws.path, take)
        self.assertFalse(song.display["undo"])
        self.assertEqual(song.view["score"], self.ws.snapshot()["score"])
        self.call("clip", id="one", start=14)
        self.assertEqual(song.display["tracks"][0]["clips"][0]["start"], 14)
        self.assertEqual(self.ws.current_token(), token)
        self.assertEqual(self.ws.snapshot()["score"]["clips"]["one"]["span"], [13, 24013])
        with self.assertRaises(ValueError):
            self.call("fork", path=self.ws.path)

    def test_mixer_edit_keeps_overlapping_notes_in_paint_order(self):
        self.call("new", path=self.root / "layers.sqlite", bpm=120, seconds=1)
        song = self.bridge.song
        note = dict(instrument="01", pitch=65, velocity=80, span=[100, 5000])
        song.ws.edit([dict(path=["notes"], value={"z": note})],
                     expected=song.view["token"], actor="other")
        self.bridge.poll()
        self.call("note", id="", **note)
        before = song.display["tracks"][0]["notes"]
        self.assertEqual(before[0]["id"], "z")
        self.call("track", track="backing", field="mute", value=True)
        self.assertEqual(song.display["tracks"][0]["notes"], before)

    def test_section_removal_uses_the_exact_imported_id(self):
        regions = {"Verse": [0, 1000], " Verse ": [1000, 2000]}
        self.ws.edit([dict(path=["regions"], value=regions)], expected=self.ws.current_token(), actor="other")
        self.bridge.poll()
        self.call("section", name=" Verse ", remove=True)
        self.assertEqual(self.ws.snapshot()["score"]["regions"], {"Verse": [0, 1000]})
        self.call("undo")
        self.assertEqual(self.ws.snapshot()["score"]["regions"], regions)

    def test_removing_a_section_preserves_shared_note_and_clip_beats(self):
        self.call("new", path=self.root / "labels.sqlite", bpm=120, seconds=2)
        self.call("import", path=self.samples, start=0)
        song = self.bridge.song
        clip, = song.view["score"]["clips"]
        span = [{"beat": .25}, {"beat": 1.25}]
        note = dict(instrument="01", pitch=65, velocity=80, span="Hook")
        song.ws.edit([dict(path=["regions"], value={"Hook": span}),
                      dict(path=["clips", clip, "span"], value="Hook"),
                      dict(path=["notes"], value={"melody": note})],
                     expected=song.view["token"], actor="other")
        self.bridge.poll()
        original = song.view["score"]
        self.call("section", name="Hook", remove=True)
        score = song.view["score"]
        self.assertFalse(score["regions"])
        self.assertEqual(score["notes"]["melody"]["span"], span)
        self.assertEqual(score["clips"][clip]["span"], span)
        self.call("undo")
        self.assertEqual(song.view["score"], original)

    def test_reversed_clip_is_silent_beyond_the_start_of_the_take(self):
        self.ws.edit([dict(path=["clips", "one", "speed"], value=-4),
                      dict(path=["clips", "one", "offset"], value=24000)],
                     expected=self.ws.current_token(), actor="other")
        self.bridge.poll()
        wave = self.bridge.song.display["tracks"][0]["clips"][0]["wave"]
        self.assertGreater(wave[0], .4)
        self.assertFalse(any(wave[161:]))

    def test_waveform_keeps_a_transient_between_display_columns(self):
        data = np.zeros(48000)
        data[24] = .8
        sf.write(self.root / "click.wav", data, 48000)
        self.call("import", path=self.root / "click.wav", start=0)
        peaks = self.bridge.song.display["tracks"][-1]["clips"][0]["wave"]
        self.assertEqual(peaks[0], 1)
        self.assertFalse(any(peaks[1:]))

    def test_import_rejects_unsupported_wav_without_copying_or_committing(self):
        token = self.ws.current_token()
        for subtype, endian in (("ULAW", "FILE"), ("PCM_16", "BIG")):
            path = self.root / f"{subtype}.wav"
            sf.write(path, np.zeros(1200), 48000, format="WAV", subtype=subtype, endian=endian)
            with self.assertRaisesRegex(ValueError, "PCM or float WAV"):
                self.call("import", path=path, start=0)
        self.assertEqual(self.ws.current_token(), token)
        self.assertEqual(list(self.root.glob("roomful-*.wav")), [])

    def test_truncated_source_or_copy_cannot_enter_the_workspace(self):
        token = self.ws.current_token()
        path = self.root / "short.wav"
        path.write_bytes(self.samples.read_bytes()[:-160])
        with self.assertRaisesRegex(ValueError, "truncated WAV"):
            self.call("import", path=path, start=0)
        with patch("roomful.project.shutil.copyfileobj", side_effect=lambda src, out: out.write(src.read()[:-160])):
            with self.assertRaisesRegex(ValueError, "truncated WAV"):
                self.call("import", path=self.samples, start=0)
        self.assertEqual(self.ws.current_token(), token)
        self.assertEqual(list(self.root.glob("roomful-*.wav")), [])

    def test_import_rejects_nonfinite_float_samples_without_changing_song(self):
        token = self.ws.current_token()
        for subtype, value in (("FLOAT", np.nan), ("DOUBLE", np.inf)):
            path = self.root / f"{subtype}.wav"
            sf.write(path, np.array([.1, value, .5]), 48000, subtype=subtype)
            with self.assertRaisesRegex(ValueError, "finite"):
                self.call("import", path=path, start=0)
            self.assertEqual(self.ws.current_token(), token)
            self.assertEqual(list(self.root.glob("roomful-*.wav")), [])

    def test_failed_import_removes_only_its_new_copy(self):
        original = self.samples.read_bytes()
        peer = ep.Workspace(self.ws.path)
        token = peer.current_token()

        def interrupted(src, out):
            out.write(src.read(32))
            raise OSError("disk full")

        def concurrent_edit(src, out):
            out.write(src.read())
            peer.edit([dict(path=["tracks", "backing", "gain"], value=.37)],
                      expected=token, actor="other")

        for copy, error in ((interrupted, OSError), (concurrent_edit, ep.Conflict)):
            with patch("roomful.project.shutil.copyfileobj", side_effect=copy):
                with self.assertRaises(error):
                    self.call("import", path=self.samples, start=0)
            self.assertEqual(list(self.root.glob("roomful-*.wav")), [])
            self.assertEqual(self.samples.read_bytes(), original)
        self.assertEqual(peer.snapshot()["score"]["tracks"]["backing"]["gain"], .37)

    def test_new_song_checks_workspace_extension_before_creating_files(self):
        before = set(self.root.iterdir())
        for name in ("Jam", "Jam.json"):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "sqlite"):
                self.call("new", path=self.root / name, bpm=123, seconds=1)
        self.assertEqual(set(self.root.iterdir()), before)

    def test_new_songs_takes_and_checkouts_use_project_folder_access(self):
        original = self.ws.current_token()
        with patch.object(ep, "create_workspace", wraps=ep.create_workspace) as create:
            self.call("new", path=self.root / "new.sqlite", bpm=123, seconds=1)
            new = self.bridge.song.ws
            self.call("fork", path=self.root / "take.sqlite")
            take = self.bridge.song.ws
            version = ep.inspect_project(ep.load(self.source))["project_sha256"]
            self.call("open", path=self.source, digest=version)
            copy = self.bridge.song.ws
            self.assertEqual([call.kwargs.get("shared") for call in create.call_args_list], [True] * 3)
            self.call("open", path=self.ws.path)
            self.assertEqual(create.call_count, 3)
        self.assertEqual(self.ws.current_token(), original)
        for workspace in (new, take, copy):
            other = ep.Workspace(workspace.path)
            token = workspace.current_token()
            changed = other.edit([dict(path=["tracks", "backing", "gain"], value=.37)],
                                 expected=token, actor="editor")
            self.assertEqual(workspace.current_token(), changed["token"])
            other.undo(expected=changed["token"], actor="editor")

    @unittest.skipUnless(sys.platform == "win32", "Windows file permissions")
    def test_windows_new_take_inherits_the_same_access_as_a_sibling(self):
        sibling = self.root / "sibling.txt"
        sibling.touch()
        self.call("fork", path=self.root / "take.sqlite")
        result = subprocess.check_output([
            "powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
            """$ErrorActionPreference = 'Stop'
            'sibling.txt', 'take.sqlite' | ForEach-Object {
                (Get-Acl -LiteralPath $_).GetSecurityDescriptorSddlForm('Access')
            }"""
        ], cwd=self.root, text=True, timeout=15, creationflags=subprocess.CREATE_NO_WINDOW)
        direct, take = result.splitlines()
        self.assertEqual(take, direct)

    def test_whole_song_and_passages_match_in_review_and_saved_requests(self):
        codex = self.codex()
        order = ["answer", "intro", "answer"]
        cases = [
            ({}, {}),
            (dict(track="backing"), dict(track="backing")),
            (dict(frames=[234, 12345]), dict(frames=[234, 12345])),
            (dict(regions=["intro"]), dict(region="intro", frames=[0, 12000])),
            (dict(regions=order), dict(regions=order, spans=self.bridge.song.order(order))),
        ]
        with patch("roomful.harness.subprocess.Popen") as launch:
            for i, (selection, expected) in enumerate(cases):
                with self.subTest(selection=selection):
                    self.call("review", **codex, text="idea", **selection)
                    live = json.loads(self.messages[-1]["review"]["stdin"])
                    path = self.root / f"idea-{i}.roomful.json"
                    self.call("handoff", path=path, text="idea", **selection)
                    saved = json.loads(path.read_text(encoding="utf-8"))
                    for request in (live, saved):
                        self.assertEqual(request["request"], "idea")
                        scope = {k: request[k] for k in ("track", "notes", "clips", "frames",
                                                         "region", "regions", "spans") if k in request}
                        self.assertEqual(scope, expected)
            with self.assertRaises(ValueError):
                self.call("review", **codex, text="idea", regions=["gone"])
            launch.assert_not_called()

    def test_request_passage_is_literal_and_review_is_single_use(self):
        text = "Δ $env:TEMP && ‘try it’"
        scope = dict(text=text, frames=[7, 23000], track="backing", clips=["one"])
        path = self.root / "local.roomful.json"
        self.call("handoff", path=path, **scope)
        payload = json.loads(path.read_text(encoding="utf-8"))
        for field in ("frames", "track", "clips"):
            self.assertEqual(payload[field], scope[field])
        self.assertEqual(payload["request"], text)
        self.assertNotIn(text, (self.root / payload["project"]).read_text(encoding="utf-8"))
        args = dict(**self.codex(), **scope)
        with patch("roomful.harness.subprocess.Popen") as launch:
            launch.return_value.communicate.return_value = (b"done", None)
            launch.return_value.returncode = 0
            self.call("review", **args)
            review = self.messages[-1]["review"]
            launch.assert_not_called()
            task = json.loads(review["stdin"])
            self.assertEqual(task["expected_token"], self.ws.current_token())
            self.assertEqual(task["workspace"], self.ws.path.name)
            self.assertEqual(task["request"], text)
            self.assertEqual(task["frames"], [7, 23000])
            self.assertNotIn(str(self.root), review["stdin"])
            self.assertNotIn("guide.wav", review["stdin"])
            self.call("run_harness", id=review["id"])
            self.bridge.harness.worker.join(2)
            self.assertEqual(launch.call_args.args[0], review["argv"])
            self.assertEqual(launch.call_args.kwargs["cwd"], str(self.root))
            self.assertFalse(launch.call_args.kwargs["shell"])
            launch.return_value.communicate.assert_called_once_with(review["stdin"].encode())
            self.assertEqual(self.messages[-1]["reply"], "done")
            with self.assertRaises(ValueError):
                self.call("run_harness", id=review["id"])
            self.assertEqual(launch.call_count, 1)

    def test_never_run_stale_or_unreviewed_input(self):
        args = dict(**self.codex(), text="try", track="backing")
        with patch("roomful.harness.subprocess.Popen") as launch:
            with self.assertRaises(ValueError):
                self.call("review", **args, clips=["missing"])
            self.call("review", **args)
            review = self.messages[-1]["review"]
            self.call("clip", id="one", start=22)
            with self.assertRaises(ValueError):
                self.call("run_harness", id=review["id"])
            self.call("review", **args)
            with self.assertRaises(ValueError):
                self.call("run_harness", id="unknown")
            launch.assert_not_called()

    def test_export_exact_free_interval(self):
        bounds = [317, 13479]
        output = self.root / "passage.wav"
        self.call("export", path=output, regions=[bounds])
        self.bridge.jobs.shutdown()
        expected = ep.preview(self.ws.snapshot()["project"], root=self.root,
                              start=bounds[0], stop=bounds[1])
        expected.export(self.root / "reference.wav")
        actual, rate = sf.read(output)
        self.assertEqual(rate, 48000)
        self.assertEqual(len(actual), bounds[1] - bounds[0])
        np.testing.assert_array_equal(actual, sf.read(self.root / "reference.wav")[0])

    def test_visit_order_and_clock(self):
        route = self.bridge.song.order(["answer", "intro", "answer"])
        self.assertEqual(route, [[12000, 48000], [0, 12000], [12000, 48000]])
        self.assertEqual(playhead(route, 35999), 47999)
        self.assertEqual(playhead(route, 36000), 0)
        self.assertEqual(playhead(route, 48000), 12000)
        with self.assertRaises(ValueError):
            self.bridge.song.order(["absent"])

    def test_unavailable_workspace_reports_once_until_poll_recovers_or_song_changes(self):
        with patch.object(ep.Workspace, "current_token", side_effect=OSError("offline")):
            self.bridge.poll()
            self.bridge.poll()
        self.assertEqual(self.messages.count(dict(error="offline")), 1)
        self.bridge.poll()
        with patch.object(ep.Workspace, "current_token", side_effect=OSError("offline")):
            self.bridge.poll()
            self.bridge.poll()
        self.assertEqual(self.messages.count(dict(error="offline")), 2)
        self.call("new", path=self.root / "another.sqlite", bpm=120, seconds=1)
        with patch.object(ep.Workspace, "current_token", side_effect=OSError("offline")):
            self.bridge.poll()
        self.assertEqual(self.messages.count(dict(error="offline")), 3)

    def test_preserve_original_verify_checkout_and_observe_external_change(self):
        original = self.source.read_bytes()
        with patch.object(ep, "play") as play, patch.object(ep, "preview") as preview:
            inspected = ep.inspect_project(self.source)
            with self.assertRaises(ValueError):
                checkout(self.source, "wrong-digest")
            opened = checkout(self.source, inspected["project_sha256"])
            self.assertNotEqual(opened.path, self.ws.path)
            peer = ep.Workspace(self.ws.path)
            token = peer.current_token()
            peer.edit([{"path": ["tracks", "backing", "gain"], "value": .37}],
                      expected=token, actor="other")
            with self.assertRaises(ep.Conflict):
                self.call("track", track="backing", field="solo", value=True)
            self.bridge.poll()
            self.assertEqual(self.messages[-1]["song"]["tracks"][0]["gain"], .37)
            self.call("track", track="backing", field="mute", value=True)
            self.assertTrue(peer.snapshot()["score"]["tracks"]["backing"]["mute"])
            self.call("undo")
            self.assertNotIn("mute", peer.snapshot()["score"]["tracks"]["backing"])
            self.call("redo")
            self.call("publish", path=self.root / "new.json")
            second = ep.open_revision(self.root / "new.json")
            self.assertEqual(second.parent, ep.open_revision(self.source).id)
            with self.assertRaises(FileExistsError):
                self.call("publish", path=self.source)
            self.assertEqual(original, self.source.read_bytes())
            preview.assert_not_called()
            play.assert_not_called()

    def test_new_song_notes_and_clip_edit(self):
        self.call("new", path=self.root / "keys.sqlite", bpm=120, bars=4)
        self.call("note", id="", instrument="01", pitch=68, velocity=82, span=[{"beat": 1}, {"beat": 2}])
        note, = self.bridge.song.display["tracks"][0]["notes"]
        self.assertEqual((24000, 48000), (note["start"], note["end"]))
        self.call("note", id=note["id"], pitch=69, velocity=84, move=False)
        changed = self.bridge.song.ws.snapshot()["score"]["notes"][note["id"]]
        self.assertEqual(changed["pitch"], 69)
        self.assertEqual(changed["span"], [{"beat": 1}, {"beat": 2}])
        self.call("note", id=note["id"], remove=True)
        self.assertEqual(self.bridge.song.display["tracks"][0]["notes"], [])
        self.call("import", path=self.samples, start=48000)
        clip, = self.bridge.song.display["tracks"][-1]["clips"]
        self.assertTrue(max(clip["wave"]) > .9)
        self.call("clip", id=clip["id"], start=96000)
        self.assertEqual(self.bridge.song.display["tracks"][-1]["clips"][0]["end"], 144000)

    def test_erase_stroke_is_one_reversible_edit_and_keeps_the_recording(self):
        self.call("new", path=self.root / "erase.sqlite", bpm=120, seconds=4)
        self.call("notes", items=[dict(id="", instrument="01", pitch=pitch, velocity=90,
                                      span=[1000, 4000]) for pitch in (60, 62, 64)])
        self.call("import", path=self.samples, start=1000)
        song = self.bridge.song
        before = song.view["score"]
        notes = list(before["notes"])
        clip, = before["clips"]
        wav = self.root / before["takes"][before["clips"][clip]["take"]]
        original = wav.read_bytes()
        with patch.object(ep, "play") as play:
            self.call("erase", notes=[notes[0], notes[1], notes[0]], clips=[clip])
            erased = song.view["score"]
            self.assertEqual(set(erased["notes"]), {notes[2]})
            self.assertEqual(erased["clips"], {})
            self.assertEqual(erased["takes"], before["takes"])
            self.assertEqual(wav.read_bytes(), original)
            self.call("undo")
            self.assertEqual(song.view["score"], before)
            self.call("redo")
            self.assertEqual(song.view["score"], erased)
            play.assert_not_called()

    def test_erase_rejects_a_stale_or_missing_hit_without_partial_changes(self):
        token = self.ws.current_token()
        with self.assertRaises(ValueError):
            self.call("erase", clips=["one", "gone"])
        self.assertEqual(self.ws.current_token(), token)
        self.call("clip", id="one", start=1234)
        with self.assertRaises(ValueError):
            self.bridge.handle(dict(op="erase", token=token, clips=["one"]))
        self.assertEqual(self.ws.snapshot()["score"]["clips"]["one"]["span"], [1234, 25234])

    def test_offline_requests_are_literal_and_optional(self):
        request = 'Try "echo" & $(echo) on the café line.\nKeep the dry take.'
        path = self.root / "mix.roomful.json"
        with patch("subprocess.Popen") as launch, patch.object(ep, "play") as play:
            self.call("handoff", path=path, text=request, region="answer")
            launch.assert_not_called()
            play.assert_not_called()
        task = json.loads(path.read_text(encoding="utf-8"))
        project = self.root / task["project"]
        self.assertEqual(task, dict(version=1, project=project.name, region="answer",
                                    request=request, frames=[12000, 48000],
                                    project_sha256=ep.inspect_project(project)["project_sha256"]))
        self.assertNotIn("echo", project.read_text(encoding="utf8"))
        with self.assertRaises(FileExistsError):
            roomful.handoff(self.source, "another", out=path)
        out = self.root / "other.roomful.json"
        for text, region in [("", None), ("  ", None), ("try", "missing")]:
            with self.assertRaises(ValueError):
                roomful.handoff(self.source, text, region=region, out=out)
        self.assertFalse(out.exists())
        with self.assertRaises(ValueError):
            roomful.handoff(self.source, "test", out=self.root / "nested" / out.name)
        roomful.handoff(self.source, "try it", out=out)
        self.assertNotIn("region", json.loads(out.read_text()))
        self.assertNotIn("frames", json.loads(out.read_text()))

    def test_export_matches_endpin_and_preserves_audio(self):
        original = self.samples.read_bytes()
        wav, expected = self.root / "answer.wav", self.root / "expected.wav"
        with patch.object(ep, "play") as play:
            self.call("export", path=wav, regions=["answer"])
            self.bridge.jobs.shutdown()
            play.assert_not_called()
        self.assertTrue(self.messages[-1].get("exported"), self.messages)
        ep.preview(self.source, start=12000, stop=48000).export(expected)
        self.assertEqual(wav.read_bytes(), expected.read_bytes())
        with self.assertRaises(FileExistsError):
            export_wav(self.bridge.song.view["project"], self.root, [12000, 48000], self.samples)
        self.assertEqual(self.samples.read_bytes(), original)

    def test_only_an_explicit_caller_selected_command_receives_the_literal_request(self):
        request = 'Try "echo" & keep the dry take.\nUse the café line.'
        command = ["chosen-harness", "--dry-run"]
        with patch("subprocess.run") as run:
            with self.assertRaises(ValueError):
                roomful.ask(self.source, request, command=command, region="missing")
            run.assert_not_called()
            roomful.ask(self.source, request, command=command, region="answer")
            task = json.loads(run.call_args.kwargs["input"])
            self.assertEqual(run.call_args.args, (command,))
            self.assertEqual(run.call_args.kwargs["cwd"], self.root)
            self.assertEqual(task["request"], request)
            self.assertEqual(task["frames"], [12000, 48000])
            self.assertNotIn("command", task)

    def listen(self, *, regions=None, start=0, follow=False, loop=False):
        before = len(self.messages)
        self.call("play", regions=regions or [], start=start, follow=follow, loop=loop)
        self.bridge.audio.thread.join(8)
        self.assertFalse(self.bridge.audio.active())
        events = self.messages[before:]
        self.assertFalse([e for e in events if "error" in e])
        self.assertEqual(events[-1], dict(stopped=True))
        return events

    def test_each_play_rebuilds_a_mix_with_volatile_sources(self):
        self.ws.edit([dict(path=["instruments"], value={
            "sampler": dict(op="sample", files={"audio": "guide.wav"}, cache=False)}),
            dict(path=["tracks", "backing", "instruments"], value=["sampler"])],
            expected=self.ws.current_token(), actor="other")
        self.bridge.poll()
        with patch.object(ep, "play") as play, patch.object(ep, "prepare_mix", wraps=ep.prepare_mix) as build:
            play.return_value.running.return_value = False
            self.listen()
            self.listen()
            self.call("track", track="backing", field="pan", value=.5)
            self.listen()
            self.assertEqual(build.call_count, 3)
            self.assertEqual(len({call.kwargs["store"] for call in build.call_args_list}), 1)

    def test_cached_mix_starts_with_verified_faders_and_invalidates_on_clip_edit(self):
        with patch.object(ep, "play") as play, patch.object(ep, "prepare_mix", wraps=ep.prepare_mix) as build:
            play.return_value.running.return_value = False
            self.listen()
            bank = play.call_args.args[0]
            for field, value in (("gain", .35), ("pan", -.5), ("solo", True), ("mute", True)):
                self.call("track", track="backing", field=field, value=value)
                self.listen(regions=["answer"])
            self.call("undo")
            self.call("section", name="Bridge", span=[111, 2000])
            events = self.listen()
            self.assertEqual(build.call_count, 1)
            self.assertEqual(play.call_args.args[0], bank)
            self.assertFalse(any("Preparing audio" in e.get("status", "") for e in events))
            # Exercise the actual initial graph, including the first audio block.
            heard = self.root / "heard.wav"
            ep.rehearse(self.samples, self.root / "dry.wav", backing=bank, monitor_file=heard,
                        graph=play.call_args.kwargs["graph"], route=play.call_args.kwargs["route"])
            expected = ep.preview(self.ws.snapshot()["project"], root=self.root, start=0,
                                  stop=48000, store=self.root / "preview").audio()
            self.assertGreater(np.max(np.abs(expected)), .01)
            np.testing.assert_allclose(sf.read(heard, dtype="float32")[0].T, expected, atol=1e-7)
            self.call("clip", id="one", start=90)
            self.listen()
            self.assertEqual(build.call_count, 2)
            store = build.call_args.kwargs["store"]
            self.assertEqual(build.call_args_list[0].kwargs["store"], store)
            moved, _ = sf.read(play.call_args.args[0])
            self.assertFalse(moved[:90].any())
            self.assertTrue(moved[90:200].any())
            with patch("roomful.transport._RENDER_BUDGET", 0):
                self.call("undo")
                self.listen()
            self.assertNotEqual(build.call_args.kwargs["store"], store)
            self.assertFalse(store.exists())
            self.assertFalse(bank.exists())

    def test_long_song_skips_oversized_live_bank_and_can_play_a_short_passage(self):
        self.call("new", path=self.root / "long.sqlite", bpm=120, seconds=360)
        song = self.bridge.song.display
        self.assertEqual(song["live_frames"], 16777216)
        self.assertGreater(song["frames"], song["live_frames"])
        with patch.object(ep, "prepare_mix") as prepare, patch.object(ep, "play") as play:
            self.call("play", regions=[], start=0, follow=False, loop=False)
            self.bridge.audio.thread.join(5)
            self.assertTrue(any("Follow score" in e.get("error", "") for e in self.messages))
            prepare.assert_not_called()
            play.assert_not_called()
            self.assertIsNone(self.bridge.audio.cache)
            prepare.return_value.controls = {}
            play.return_value.running.return_value = False
            self.listen(regions=[[0, song["live_frames"]]])
            self.assertEqual(prepare.call_args.kwargs["region"], [0, song["live_frames"]])
            play.assert_called_once()

    def test_cache_never_bypasses_source_verification(self):
        with patch.object(ep, "play") as play:
            play.return_value.running.return_value = False
            self.listen()
            sf.write(self.samples, np.zeros(48000), 48000)
            self.call("play", regions=[], start=0, follow=False, loop=False)
            self.bridge.audio.thread.join(5)
            self.assertTrue(any("error" in event for event in self.messages))
            play.assert_called_once()

    def scripted_session(self, frames, *jumps):
        session = MagicMock()
        states = list(frames)
        session.running.side_effect = lambda: bool(states)
        session.seek.return_value = {"id": 7}

        def status():
            if session.status.call_count == 1:
                for serial, frame in enumerate(jumps, 1):
                    self.call("seek", frame=frame, serial=serial)
            return states.pop(0)

        session.status.side_effect = status
        return session

    def test_live_seek_waits_for_applied_frame_and_uses_latest_target(self):
        session = self.scripted_session([
            dict(played_frames=4000),
            dict(played_frames=4096, applied=6, last_applied_frame=3999),
            dict(played_frames=5140, applied=7, last_applied_frame=4100),
            dict(played_frames=30100),
        ], 18000, 22000)
        with patch.object(ep, "play", return_value=session) as play:
            events = self.listen(regions=["answer"])
            play.assert_called_once()
            session.seek.assert_called_once_with(10000)
            self.assertEqual([e for e in events if "frame" in e], [dict(frame=23040, serial=2)])

    def test_live_backward_seek_finishes_the_missing_tail_without_rendering_again(self):
        session = self.scripted_session([
            dict(played_frames=24000),
            dict(played_frames=26000, applied=7, last_applied_frame=24200),
        ], 7000)
        tail = self.scripted_session([dict(played_frames=128)])
        with patch.object(ep, "play", side_effect=[session, tail]) as play, \
                patch.object(ep, "prepare_mix", wraps=ep.prepare_mix) as build:
            events = self.listen()
            session.seek.assert_called_once_with(7000)
            self.assertEqual(play.call_args.kwargs["route"], [[30800, 48000]])
            self.assertEqual([e["frame"] for e in events if "frame" in e], [8800, 30928])
            self.assertEqual(play.call_count, 2)
            build.assert_called_once()

    def test_live_seek_in_repeated_section_order_preserves_next_visit(self):
        session = self.scripted_session([
            dict(played_frames=1000),
            dict(played_frames=1200, applied=7, last_applied_frame=1200),
            dict(played_frames=1900),
        ], 11500)
        with patch.object(ep, "play", return_value=session):
            events = self.listen(regions=["answer", "intro"], loop=True)
            session.seek.assert_called_once_with(47500)
            self.assertEqual([e["frame"] for e in events if "frame" in e], [11500, 12200])

    def test_seek_and_mixer_change_while_preparing_start_at_requested_frame(self):
        prepare = ep.prepare_mix

        def edit_during_build(*args, **kwargs):
            self.call("track", track="backing", field="gain", value=.37)
            self.call("track", track="backing", field="mute", value=True)
            self.call("seek", frame=7500, serial=1)
            return prepare(*args, **kwargs)

        with patch.object(ep, "prepare_mix", side_effect=edit_during_build) as build, \
                patch.object(ep, "play", return_value=self.scripted_session([dict(played_frames=12)])) as play:
            events = self.listen()
            build.assert_called_once()
            play.assert_called_once()
            play.return_value.replace.assert_not_called()
            self.assertEqual(play.call_args.kwargs["route"], [[7500, 48000]])
            self.assertIn(dict(frame=7512, serial=1), events)
            heard = self.root / "muted.wav"
            ep.rehearse(self.samples, self.root / "dry.wav", backing=play.call_args.args[0],
                        monitor_file=heard, graph=play.call_args.kwargs["graph"])
            self.assertFalse(sf.read(heard)[0].any())

    def test_live_prepare_keeps_the_current_audition_and_later_commits(self):
        prepare = ep.prepare_mix
        session = self.scripted_session([dict(played_frames=12), dict(played_frames=24)])

        def during_build(*args, **kwargs):
            self.call("track", track="backing", field="gain", value=.7)
            self.call("audition", track="backing", field="gain", value=0.)
            return prepare(*args, **kwargs)

        def start(*args, **kwargs):
            self.call("track", track="backing", field="gain", value=.3)
            return session

        with patch.object(ep, "prepare_mix", side_effect=during_build), \
                patch.object(ep, "play", side_effect=start) as play:
            self.listen()
        session.replace.assert_called_once()
        heard = self.root / "audition.wav"
        ep.rehearse(self.samples, self.root / "dry.wav", backing=play.call_args.args[0],
                    monitor_file=heard, graph=play.call_args.kwargs["graph"])
        self.assertFalse(sf.read(heard)[0].any())

    def test_seeking_before_the_starting_cue_expands_the_prepared_bank(self):
        session = self.scripted_session([dict(played_frames=500)], 5000)
        with patch.object(ep, "play", side_effect=[session, self.scripted_session([])]) as play, \
                patch.object(ep, "prepare_mix", wraps=ep.prepare_mix) as prepare:
            self.listen(start=24000)
            first, second = play.call_args_list
            self.assertEqual([c.kwargs["region"] for c in prepare.call_args_list],
                             [[24000, 48000], [5000, 48000]])
            self.assertEqual(first.kwargs["route"], [[0, 24000]])
            self.assertEqual(second.kwargs["route"], [[0, 43000]])
            session.seek.assert_not_called()

    def test_passage_audio_matches_endpin_and_reuses_bank_for_smaller_visits(self):
        start, end = 5071, 18501
        with patch.object(ep, "play") as play, patch.object(ep, "prepare_mix", wraps=ep.prepare_mix) as prepare:
            play.return_value.running.return_value = False
            self.listen(regions=[[start, end]])
            bank = play.call_args.args[0]
            self.assertEqual(sf.info(bank).frames, end - start)
            self.assertEqual(prepare.call_args.kwargs["region"], [start, end])
            self.assertEqual(play.call_args.kwargs["route"], [[0, end - start]])
            clock, heard = self.root / "clock.wav", self.root / "output.wav"
            sf.write(clock, np.zeros(end - start), 48000)
            ep.rehearse(clock, self.root / "dry.wav", backing=bank, monitor_file=heard,
                        graph=play.call_args.kwargs["graph"], route=play.call_args.kwargs["route"])
            expected = ep.preview(self.ws.snapshot()["project"], root=self.root, start=start,
                                  stop=end, store=self.root / "preview").audio()
            np.testing.assert_allclose(sf.read(heard, dtype="float32")[0].T, expected, atol=1e-7)
            self.listen(regions=[[start, end]], start=start + 901)
            self.assertEqual(play.call_args.kwargs["route"], [[901, end - start]])
            self.listen(regions=[[12000, 15000], [6100, 7300], [12000, 15000]])
            self.assertEqual(play.call_args.kwargs["route"], [[6929, 9929], [1029, 2229], [6929, 9929]])
            prepare.assert_called_once()

    def test_follow_seek_and_replay_keep_one_session_and_follow_commits(self):
        blocks = []

        def receive(data):
            blocks.append(np.frombuffer(data, dtype="<f4").reshape(-1, 2).T)
            if len(blocks) == 1:
                self.call("seek", frame=17000, serial=1)
            return len(data)

        def preview():
            return ep.preview(self.ws.snapshot()["project"], root=self.root, start=0,
                              stop=48000, store=self.root / "preview").audio()

        with patch("roomful.transport.shutil") as tools, patch("roomful.transport.subprocess") as output:
            tools.which.return_value = "player"
            player = output.Popen.return_value.__enter__.return_value
            player.stdin.write.side_effect = receive
            player.wait.return_value = player.poll.return_value = 0
            expected = preview()
            events = self.listen(regions=["answer"], follow=True)
            session = self.bridge.audio.session
            self.assertIn(dict(frame=17512, status="Following score", serial=1), events)
            output.Popen.assert_called_once()
            np.testing.assert_allclose(np.concatenate(blocks, axis=1),
                                       np.concatenate([expected[:, 12000:12512], expected[:, 17000:]], axis=1),
                                       atol=1e-7)
            self.assertFalse(session.status()["playing"])
            self.call("seek", frame=19000)
            self.assertEqual(session.status()["position"], 19000)
            self.call("track", field="gain", track="backing", value=.25)
            blocks.clear()
            player.stdin.write.side_effect = lambda data: blocks.append(
                np.frombuffer(data, dtype="<f4").reshape(-1, 2).T)
            self.listen(regions=["answer"], start=19000, follow=True)
            self.assertIs(self.bridge.audio.session, session)
            self.assertEqual(session.status()["active"], self.ws.current_token())
            np.testing.assert_allclose(np.concatenate(blocks, axis=1), preview()[:, 19000:], atol=1e-7)
            self.call("release_follow")
            self.assertTrue(session.status()["closed"])

    def test_follow_seek_while_writing_last_block_resumes_at_target(self):
        blocks = []

        def receive(data):
            blocks.append(data)
            if len(blocks) == 1:
                self.call("seek", frame=128, serial=1)
            return len(data)

        with patch("roomful.transport.shutil") as tools, patch("roomful.transport.subprocess") as output:
            tools.which.return_value = "player"
            player = output.Popen.return_value.__enter__.return_value
            player.stdin.write.side_effect = receive
            player.wait.return_value = player.poll.return_value = 0
            events = self.listen(regions=[[0, 512]], follow=True)
        self.assertEqual(len(blocks), 2)
        self.assertEqual(blocks[1], blocks[0][128 * 2 * 4:])
        self.assertIn(dict(frame=512, status="Following score", serial=1), events)

    def test_follow_starts_at_the_cue_and_clearing_the_range_releases_the_old_session(self):
        sessions = []

        def receive(data):
            if not sessions:
                sessions.append(self.bridge.audio.session)
                self.call("seek", frame=45000, serial=1, clear_range=True)
            return len(data)

        with patch("roomful.transport.shutil") as tools, patch("roomful.transport.subprocess") as output:
            tools.which.return_value = "player"
            player = output.Popen.return_value.__enter__.return_value
            player.stdin.write.side_effect = receive
            player.wait.return_value = player.poll.return_value = 0
            events = self.listen(regions=["intro"], start=2000, follow=True)
            self.assertIn(dict(frame=2512, status="Following score", serial=0), events)
            self.assertIn(dict(frame=45512, status="Following score", serial=1), events)
            self.assertTrue(sessions[0].status()["closed"])
            retained = self.bridge.audio.session
            self.listen(start=46000, follow=True)
            self.assertIs(self.bridge.audio.session, retained)
            with patch.object(ep, "play") as play:
                play.return_value.running.return_value = False
                self.listen(regions=["intro"])
            self.assertTrue(retained.status()["closed"])

    def test_live_fader_release_retries_after_an_airlathe_crossfade(self):
        session = self.scripted_session([dict(played_frames=i) for i in (0, 128, 256)])

        def start(*args, **kwargs):
            for gain in (.9, .5):
                self.call("audition", track="backing", field="gain", value=gain)
            return session

        def replace(graph):
            if session.replace.call_count == 1:
                self.call("track", track="backing", field="gain", value=.2)
            elif session.replace.call_count == 2:
                raise RuntimeError("previous replacement is still pending or fading")

        session.replace.side_effect = replace
        with patch.object(ep, "play", side_effect=start):
            self.listen()
        self.assertEqual(session.replace.call_count, 3)
        first, rejected, retry = session.replace.call_args_list
        self.assertNotEqual(first, rejected)
        self.assertEqual(rejected, retry)
        expected = MagicMock()
        self.bridge.audio.cache.mix.sync(expected, self.bridge.song.view["project"])
        self.assertEqual(expected.replace.call_args.args, retry.args)
        session.stop.assert_not_called()

    def test_output_is_explicit_and_live_faders_reach_the_session(self):
        listener = MagicMock()
        listener.status.return_value = {"played_frames": 0}
        listener.running.return_value = True
        with patch.object(ep, "play", return_value=listener) as start:
            self.call("play", regions=["intro"], start=0, follow=False, loop=False)
            deadline = time.monotonic() + 15
            while not start.called and time.monotonic() < deadline:
                time.sleep(.01)
            self.assertTrue(start.called, self.messages)
            self.assertFalse(start.call_args.kwargs["wait"])
            self.assertEqual(start.call_args.kwargs["route"], [[0, 12000]])
            self.call("audition", track="backing", field="gain", value=.35)
            while not listener.replace.called and time.monotonic() < deadline:
                time.sleep(.01)
            self.call("track", track="backing", field="pan", value=.2)
            while listener.replace.call_count < 2 and time.monotonic() < deadline:
                time.sleep(.01)
            self.call("stop")
            self.bridge.audio.thread.join(5)
            self.assertEqual(listener.replace.call_count, 2)
            listener.stop.assert_called_once()
            self.assertFalse(any("error" in e for e in self.messages))

    def test_explicit_wav_play_never_edits_the_score(self):
        token = self.ws.current_token()
        with patch.object(ep, "play") as start:
            start.return_value.running.return_value = False
            self.call("play_file", path=self.samples)
            self.bridge.audio.thread.join(3)
            start.assert_called_once_with(self.samples, wait=False)
            start.return_value.wait.assert_called_once()
        self.assertEqual(token, self.ws.current_token())

    def test_follow_release_at_original_value_clears_pending_fader_preview(self):
        self.call("track", track="backing", field="gain", value=.8)
        stream = MagicMock()
        stream.controls = {"backing": {"gain": .8, "pan": 0, "mute": False, "solo": False}}
        stream.status.return_value = dict(temporary=True)
        token = self.ws.current_token()
        self.bridge.follow = True
        self.bridge.audio.visits = [[0, 48000]]
        with patch.object(self.bridge.audio, "active", return_value=True):
            self.call("audition", track="backing", field="gain", value=.1)
            self.call("track", track="backing", field="gain", value=.8)
        self.assertEqual(self.ws.current_token(), token)
        self.bridge.audio._audition(stream)
        self.assertEqual(stream.adjust.call_args_list[0].args[0]["backing"]["gain"], .1)
        stream.adjust.assert_called_with(None)

    def test_follow_waits_for_a_cold_window_and_auditions_without_hardware(self):
        player = MagicMock()
        player.stdin = io.BytesIO()
        player.wait.return_value = player.poll.return_value = 0
        follow = MagicMock()
        follow.rate = 48000
        follow.controls = {"backing": {"gain": 1, "pan": 0, "mute": False, "solo": False}}
        follow.play.side_effect = lambda: self.call("audition", track="backing", field="gain", value=.45)
        follow.wait_ready.side_effect = [TimeoutError(), {}]
        follow.read.side_effect = [None, np.zeros((2, 32)), np.empty((2, 0))]
        follow.status.return_value = dict(position=32, error=None, buffer_error=None, pending=None, temporary=False)
        with patch.object(ep, "PlaybackSession") as stream, patch("shutil.which", return_value="player"), \
                patch("subprocess.Popen") as process:
            stream.return_value.__enter__.return_value = follow
            process.return_value.__enter__.return_value = player
            events = self.listen(regions=["intro"], follow=True, loop=True)
            self.assertTrue(stream.call_args.kwargs["loop"])
            self.assertEqual(stream.call_args.kwargs["region"], [0, 12000])
            self.assertEqual([e["frame"] for e in events if "frame" in e], [32])
            self.assertEqual(follow.adjust.call_args.args[0]["backing"]["gain"], .45)
            self.assertNotIn(str(self.root), str(process.call_args.args))
            follow.stop.assert_called_once()
            self.call("new", path=self.root / "another.sqlite", bpm=100, seconds=1)
            stream.return_value.__exit__.assert_called_once()

    def test_pitch_preview_uses_a_live_graph_only_when_requested(self):
        with patch.object(ep, "play") as play:
            self.call("pitch", pitch=69)
            self.bridge.tones.close()
            play.assert_called_once()
            self.assertIn("hz", play.call_args.kwargs["graph"]["nodes"])
            session = play.return_value
            session.set.assert_any_call("hz", 440, ramp=48)
            session.stop.assert_called_once()


class DesktopTests(unittest.TestCase):
    def test_create_song_after_demo_cannot_open(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Night Bloom").write_text("occupied")
            song = root / "new.sqlite"
            commands = [dict(op="demo"), dict(op="new", path=str(song), bpm=120, seconds=1)]
            child = subprocess.run([sys.executable, "-m", "roomful.bridge"],
                                   input="".join(json.dumps(cmd) + "\n" for cmd in commands).encode(),
                                   capture_output=True, timeout=20, env=dict(os.environ, ROOMFUL_HOME=tmp))
            self.assertEqual(child.returncode, 0, child.stderr)
            failed, opened = map(json.loads, child.stdout.splitlines())
            self.assertIn("error", failed)
            self.assertEqual(Path(opened["song"]["workspace"]), song)

    def test_demo_and_clean_shutdown_over_private_pipes(self):
        with tempfile.TemporaryDirectory() as tmp:
            child = subprocess.run([sys.executable, "-m", "roomful.bridge"], input=b'{"op":"demo"}\n',
                                   capture_output=True, timeout=20, env=dict(os.environ, ROOMFUL_HOME=tmp))
            self.assertEqual(child.returncode, 0, child.stderr)
            song = json.loads(child.stdout)["song"]
            self.assertEqual(len(song["tracks"]), 6)
            self.assertEqual(song["regions"][0]["name"], "Intro")
            self.assertFalse(song["undo"])
            self.assertIn("notes", song["tracks"][0])

    def test_real_reference_tone_graph_in_a_device_free_rehearsal(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            source, out = folder / "source.wav", folder / "heard.wav"
            with wave.open(str(source), "wb") as wav:
                wav.setparams((1, 2, 48000, 0, "NONE", ""))
                wav.writeframes(bytes(48000))
            def rehearse(clock, *, graph, **kwargs):
                return ep.rehearse(source, folder / "dry.wav", backing=clock, monitor_file=out,
                                   graph=graph, paced=True, wait=False)
            with patch.object(ep, "play", side_effect=rehearse):
                preview = PitchPreview(lambda **ev: None)
                try:
                    preview.commands.put(69)
                    time.sleep(.32)
                finally:
                    preview.close()
            samples, rate = sf.read(out)
            self.assertEqual(rate, 48000)
            self.assertGreater(abs(samples).max(), .05)
            self.assertLess(abs(samples).max(), .1)
