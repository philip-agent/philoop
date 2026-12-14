"""Black-box workspace and audio checks. No hardware, network or agent service."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import endpin as ep
import numpy as np
import soundfile as sf

import roomful
from roomful.bridge import Bridge
from roomful.project import checkout, export_wav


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

    def test_waveform_starts_at_source_offset_even_at_extreme_speed(self):
        for speed in (1e308, -1e308):
            with self.subTest(speed=speed), np.errstate(all="raise"):
                peaks = self.bridge.song.waveform("guide.wav", dict(offset=24000, speed=speed), 48000, 640)
                self.assertAlmostEqual(peaks[0], .5, places=2)
                self.assertFalse(any(peaks[1:]))

    def test_waveform_silences_fractional_positions_beyond_the_last_sample(self):
        peaks = self.bridge.song.waveform("guide.wav", dict(offset=47999, speed=.5), 48000, 640)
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
            self.assertEqual([call.kwargs.get("schema") for call in create.call_args_list], [2] * 3)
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

    def test_desktop_pipe_cannot_start_audio_or_write_gestures(self):
        bridge = Bridge(lambda **event: self.fail(str(event)), desktop=True)
        self.addCleanup(bridge.close)
        bridge.song = self.bridge.song
        with patch.object(ep, "preview", side_effect=AssertionError), \
                patch.object(ep, "play", side_effect=AssertionError):
            for op in ("play", "play_file", "seek", "pitch", "audition", "track", "notes",
                       "clip", "erase", "undo", "redo"):
                with self.assertRaisesRegex(ValueError, "authoring operation"):
                    bridge.handle(dict(op=op))


class DesktopTests(unittest.TestCase):
    def test_create_song_after_demo_cannot_open(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Night Bloom").write_text("occupied")
            song = root / "new.sqlite"
            commands = [dict(op="demo"), dict(op="new", path=str(song), bpm=120, seconds=1)]
            child = subprocess.run([sys.executable, "-m", "roomful.bridge"],
                                   input="".join(json.dumps(cmd) + "\n" for cmd in commands).encode(),
                                   creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                                   capture_output=True, timeout=20, env=dict(os.environ, ROOMFUL_HOME=tmp))
            self.assertEqual(child.returncode, 0, child.stderr)
            failed, opened = map(json.loads, child.stdout.splitlines())
            self.assertIn("error", failed)
            self.assertEqual(Path(opened["song"]["workspace"]), song)

    def test_demo_and_clean_shutdown_over_private_pipes(self):
        with tempfile.TemporaryDirectory() as tmp:
            child = subprocess.run([sys.executable, "-m", "roomful.bridge"], input=b'{"op":"demo"}\n',
                                   creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                                   capture_output=True, timeout=20, env=dict(os.environ, ROOMFUL_HOME=tmp))
            self.assertEqual(child.returncode, 0, child.stderr)
            song = json.loads(child.stdout)["song"]
            self.assertEqual(len(song["tracks"]), 6)
            self.assertEqual(song["regions"][0]["name"], "Intro")
            self.assertFalse(song["undo"])
            self.assertIn("notes", song["tracks"][0])
