"""Use synthetic songs, a local stdio client and mocked external harnesses."""

import base64
import json
import os
import subprocess
import sys
import tempfile
import threading
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

import endpin as ep
import numpy as np
import soundfile as sf

from roomful.bridge import Bridge
from roomful.listen import Listener
from roomful.listening import GEMINI_DEFAULTS, Listening
from roomful.providers import PROVIDERS


class ListeningTests(unittest.TestCase):
    def setUp(self):
        temp = self.enterContext(tempfile.TemporaryDirectory())
        self.root = Path(temp).resolve()
        self.song = self.root / "Song with spaces"
        self.song.mkdir()
        sf.write(self.song / "take.wav", np.linspace(0, .6, 48000), 48000)
        score = dict(tracks={"backing": {"gain": .8}}, takes={"take": "take.wav"},
                     regions={"intro": [57, 12031], "answer": [24789, 42000]},
                     clips={"voice": {"span": [0, 48000], "take": "take"}})
        project = ep.arrange(ep.new_song(frames=48000 * 24), score)
        self.ws = ep.create_workspace(ep.save_revision(project, self.song / "base.json"),
                                      self.song / "loop.sqlite")
        self.messages = []
        self.bridge = Bridge(lambda **event: self.messages.append(event))
        self.addCleanup(self.bridge.close)
        self.bridge.load(self.ws)
        self.token = self.ws.current_token()
        self.enterContext(patch("roomful.providers.location", return_value=self.root / "unused"))
        self.enterContext(patch("roomful.providers.search_paths", return_value=[self.root]))
        self.enterContext(patch.dict(os.environ, {GEMINI_DEFAULTS: str(self.root / "unused.json")}))

    def review(self, provider="codex", **params):
        entry = self.root / (provider + (".exe" if os.name == "nt" else ""))
        entry.write_bytes(b"mock")
        entry.chmod(0o700)
        self.bridge.handle(dict(op="review", text="Make this quieter", token=self.token,
                                model=PROVIDERS[provider].model, entry=str(entry), provider=provider, **params))
        return self.messages[-1]["review"]

    def run_request(self, review, **params):
        self.bridge.handle(dict(op="run_harness", id=review["id"], token=self.token, **params))

    def listener(self, **params):
        view = self.ws.snapshot()
        task = dict(expected_token=view["token"], project_sha256=ep.inspect_project(view["project"])["project_sha256"],
                    **params)
        plan = Listening("codex", self.ws.path, task, view["project"], ["-"])
        plan.open()
        self.addCleanup(plan.close)
        return plan, Listener(plan.folder)

    def quieter(self):
        return self.ws.edit([dict(path=["tracks", "backing", "gain"], value=.25)],
                            actor="test", expected=self.token)["token"]

    def reference(self, bounds):
        preview = ep.preview(self.ws.snapshot()["project"], root=self.song,
                             start=bounds[0], stop=bounds[1], store=self.root / "store")
        wav = self.root / "reference.wav"
        preview.export(wav, pcm16=True)
        return wav.read_bytes()

    def test_real_stdio_tool_compares_the_same_mix_frames_across_an_endpin_edit(self):
        bounds = [5003, 21107]
        before = self.reference(bounds)
        review = self.review(listen=True, frames=bounds, track="backing", clips=["voice"])
        task = json.loads(review["stdin"])
        self.assertEqual(review["listening"]["spans"], [bounds])
        self.assertEqual(review["argv"][-1], "-")
        settings = tomllib.loads(review["argv"][-2])["mcp_servers"][task["listening"]["server"]]
        folder = Path(settings["args"][-1])
        self.assertFalse(folder.exists())
        self.assertEqual(settings["command"], sys.executable)
        self.assertEqual(settings["args"][:-1], ["-I", "-u", "-m", "roomful.listen"])
        self.assertTrue(settings["required"])

        # Keep the fake harness running while we exercise Roomful's actual MCP process.
        finish = threading.Event()
        with patch("roomful.harness.subprocess.Popen") as launch:
            launch.return_value.returncode = 0
            launch.return_value.communicate.side_effect = lambda _: (b"done", finish.wait(30))
            self.run_request(review, listen=True)
            launch.assert_called_once()
            self.assertEqual(launch.call_args.args[0], review["argv"])
        self.addCleanup(finish.set)
        proc = subprocess.Popen([settings["command"], *settings["args"]], cwd=self.song, shell=False,
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        self.addCleanup(proc.__exit__, None, None, None)

        def rpc(method, **params):
            data = dict(jsonrpc="2.0", id=2, method=method, params=params)
            proc.stdin.write((json.dumps(data) + "\n").encode())
            proc.stdin.flush()
            response = proc.stdout.readline()
            if not response:
                self.fail(proc.stderr.read().decode())
            return json.loads(response)["result"]

        rpc("initialize", protocolVersion="2025-06-18")
        proc.stdin.write(b'{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        tool, = rpc("tools/list")["tools"]
        self.assertEqual(tool["name"], "listen")
        self.assertEqual(tool["inputSchema"]["properties"]["windows"]["maxItems"],
                         task["listening"]["max_windows"])
        first = rpc("tools/call", name="listen", arguments={})["content"]
        self.assertEqual(json.loads(first[0]["text"])["frames"], bounds)
        self.assertEqual(base64.b64decode(first[1]["data"]), before)
        self.assertEqual(first[1]["mimeType"], "audio/wav")
        windows = [{"start": 6003, "stop": 6243}, {"start": 5003, "stop": 5243}]
        excerpts = rpc("tools/call", name="listen", arguments={"windows": windows})["content"]
        self.assertEqual([json.loads(block["text"])["frames"] for block in excerpts[::2]],
                         [[6003, 6243], [5003, 5243]])
        self.assertEqual(base64.b64decode(excerpts[1]["data"]), self.reference([6003, 6243]))
        token = self.quieter()
        after = self.reference(bounds)
        self.assertNotEqual(before, after)
        changed = rpc("tools/call", name="listen", arguments={"expected_token": token})["content"]
        self.assertEqual(json.loads(changed[0]["text"])["audio"], ["original", "current"])
        self.assertEqual([base64.b64decode(block["data"]) for block in changed[1:]], [before, after])
        mixed = rpc("tools/call", name="listen", arguments={"windows": windows[:1] + [
            {"start": 7000, "stop": 7240}, {"clip": "deleted", "after": 400}]})["content"]
        self.assertEqual([json.loads(block["text"])["audio"] for block in mixed if block["type"] == "text"],
                         [["original", "current"], ["current"], []])
        self.assertTrue(rpc("tools/call", name="listen", arguments={"expected_token": self.token})["isError"])
        # The next response means progress for the preceding batch has been written.
        self.bridge.poll()
        self.assertTrue(any("1 of 2 included the original" in e.get("listening", "") for e in self.messages))
        final = self.ws.edit([dict(path=["tracks", "backing", "gain"], value=.42)],
                             actor="test", expected=token)
        refined = rpc("tools/call", name="listen", arguments={})["content"]
        self.assertEqual(json.loads(refined[0]["text"])["token"], final["token"])
        self.assertEqual([base64.b64decode(block["data"]) for block in refined[1:]],
                         [before, self.reference(bounds)])
        proc.stdin.close()
        self.assertEqual(proc.wait(timeout=5), 0)
        self.bridge.poll()
        self.assertTrue(any("Before and after" in e.get("listening", "") for e in self.messages))
        finish.set()
        self.bridge.harness.worker.join(3)
        self.assertIn("Before and after", self.messages[-1]["listening"])
        self.assertFalse(folder.exists())
        self.assertEqual(list(self.song.glob("*.wav")), [self.song / "take.wav"])

    def test_plain_requests_and_handoffs_carry_no_listening_capability(self):
        with patch("roomful.harness.subprocess.Popen") as launch, patch("endpin.preview") as preview:
            plain = self.review()
            self.assertNotIn("listening", json.loads(plain["stdin"]))
            self.assertNotIn("-c", plain["argv"])
            with self.assertRaisesRegex(ValueError, "listening choice"):
                self.run_request(plain, listen=True)
            review = self.review(listen=True)
            self.assertEqual(review["listening"]["spans"], [[0, 48000 * 24]])
            with self.assertRaisesRegex(ValueError, "listening choice"):
                self.run_request(review)
            path = self.song / "ask.roomful.json"
            self.bridge.handle(dict(op="handoff", path=path, token=self.token, text="Idea", listen=True))
            self.assertNotIn("listening", json.loads(path.read_text(encoding="utf-8")))
            launch.assert_not_called()
            preview.assert_not_called()

    def test_gemini_configuration_is_local_to_one_approved_run(self):
        order = ["answer", "intro", "answer"]
        original = os.environ[GEMINI_DEFAULTS]
        with patch("roomful.harness.subprocess.Popen") as launch:
            review = self.review("gemini", listen=True, regions=order)
            audio = review["listening"]
            self.assertEqual(audio["spans"], self.bridge.song.order(order))
            settings_file = Path(audio["environment"][GEMINI_DEFAULTS])
            self.assertFalse(settings_file.exists())
            launch.return_value.communicate.return_value = (b"finished", None)
            launch.return_value.returncode = 0
            seen = []

            def capture(*args, **kwargs):
                seen.append(json.loads(Path(kwargs["env"][GEMINI_DEFAULTS]).read_text(encoding="utf-8")))
                return launch.return_value

            launch.side_effect = capture
            self.run_request(review, listen=True)
            self.bridge.harness.worker.join(2)
            self.assertEqual(seen, [audio["settings"]])
            config, = seen[0]["mcpServers"].values()
            self.assertEqual(config["includeTools"], ["listen"])
            self.assertEqual(config["args"][-1], str(settings_file.parent))
            self.assertEqual(os.environ[GEMINI_DEFAULTS], original)
            self.assertFalse(settings_file.parent.exists())
            self.assertIn("no mix previews", self.messages[-1]["listening"])
            Path(original).write_text("{}", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "existing system defaults"):
                self.review("gemini", listen=True)

    def test_a_failed_start_or_stop_revokes_the_temporary_tool(self):
        with patch("roomful.harness.subprocess.Popen") as launch:
            review = self.review("gemini", listen=True)
            folder = Path(review["listening"]["environment"][GEMINI_DEFAULTS]).parent
            launch.side_effect = OSError("mock launch failure")
            with self.assertRaisesRegex(OSError, "mock launch failure"):
                self.run_request(review, listen=True)
            self.assertFalse(folder.exists())
            self.assertFalse(self.bridge.harness.active())
            with self.assertRaisesRegex(ValueError, "Review a new request"):
                self.run_request(review, listen=True)

            review = self.review("gemini", listen=True)
            folder = Path(review["listening"]["environment"][GEMINI_DEFAULTS]).parent
            finish = threading.Event()
            self.addCleanup(finish.set)
            launch.side_effect = None
            launch.return_value.poll.return_value = None
            launch.return_value.communicate.side_effect = lambda _: (b"stopped", finish.wait(10))
            self.run_request(review, listen=True)
            listener = Listener(folder)
            self.bridge.handle(dict(op="cancel_harness"))
            launch.return_value.kill.assert_called_once()
            with self.assertRaisesRegex(ValueError, "ended"):
                listener.listen({})
            finish.set()
            self.bridge.harness.worker.join(2)
            self.assertFalse(folder.exists())
            self.assertFalse(self.bridge.harness.active())

    def test_visits_and_frame_limits_never_expand_the_reviewed_scope(self):
        plan, listener = self.listener(spans=[[57, 12031], [24789, 42000], [57, 12031]])
        for args in ({"visit": 0}, {"visit": 4}, {"visit": True}, {"start": 56},
                     {"stop": 12032}, {"start": 1.5}, {"stop": 80}, {"path": "another.wav"}):
            with self.subTest(args=args), self.assertRaises(ValueError):
                listener.listen(args)
        result, _ = listener.listen({"visit": 2})
        self.assertEqual(json.loads(result["content"][0]["text"])["frames"], [24789, 42000])
        plan.revoke()
        with self.assertRaisesRegex(ValueError, "ended"):
            listener.listen({})
        _, whole = self.listener()
        self.assertEqual(whole._bounds({}), (0, 15 * 48000, 24 * 48000))
        with self.assertRaises(ValueError):
            whole.listen({"stop": 16 * 48000})

    def test_batch_preserves_short_overlapping_and_repeated_windows_in_request_order(self):
        _, listener = self.listener(spans=[[57, 12031], [24789, 42000]])
        late = dict(visit=2, start=41000, stop=41240)
        windows = [late, dict(start=5000, stop=5240), dict(start=5120, stop=5360), late]
        bounds = [[w["start"], w["stop"]] for w in windows]
        with patch("endpin.preview", wraps=ep.preview) as preview:
            result, progress = listener.listen(dict(windows=windows, expected_token=self.token))
            preview.assert_called_once()
            self.assertEqual([list(span) for span in preview.call_args.kwargs["windows"]], bounds)
        self.assertFalse(progress["paired"])
        blocks = result["content"]
        self.assertEqual(len(blocks), 2 * len(windows))
        for frames, meta, wav in zip(bounds, blocks[::2], blocks[1::2], strict=True):
            info = json.loads(meta["text"])
            self.assertEqual(info["frames"], frames)
            self.assertEqual(info["audio"], ["original"])
            self.assertEqual(base64.b64decode(wav["data"]), self.reference(frames))

    def test_batch_follows_a_clip_while_fixed_frames_survive_movement_and_removal(self):
        _, listener = self.listener()
        windows = [dict(clip="voice", before=0, after=240), dict(start=0, stop=240)]
        original = self.reference([0, 240])
        listener.listen(dict(windows=windows))
        moved = self.ws.edit([dict(path=["clips", "voice", "span"], value=[960, 48960])],
                             actor="test", expected=self.token)
        result, progress = listener.listen(dict(windows=windows, expected_token=moved["token"]))
        self.assertTrue(progress["paired"])
        blocks = result["content"]
        self.assertEqual(len(blocks), 6)
        for index, frames in [(0, [960, 1200]), (3, [0, 240])]:
            info = json.loads(blocks[index]["text"])
            self.assertEqual(info["audio"], ["original", "current"])
            self.assertEqual(info["original_frames"], [0, 240])
            self.assertEqual(info["frames"], frames)
            self.assertEqual(base64.b64decode(blocks[index+1]["data"]), original)
            self.assertEqual(base64.b64decode(blocks[index+2]["data"]), self.reference(frames))

        self.ws.edit([dict(path=["clips", "voice"])], actor="test", expected=moved["token"])
        result, progress = listener.listen(dict(windows=windows))
        missing, fixed, before, after = result["content"]
        self.assertIsNone(json.loads(missing["text"])["frames"])
        self.assertEqual(json.loads(missing["text"])["audio"], [])
        self.assertTrue(progress["paired"])
        self.assertEqual(json.loads(fixed["text"])["audio"], ["original", "current"])
        self.assertEqual(base64.b64decode(before["data"]), original)
        self.assertEqual(base64.b64decode(after["data"]), self.reference([0, 240]))
        with patch("endpin.preview") as preview:
            absent, report = listener.listen(dict(windows=windows[:1]))
            self.assertTrue(json.loads(absent["content"][0]["text"])["missing"])
            self.assertIsNone(report)
            preview.assert_not_called()

    def test_batch_distinguishes_note_and_clip_ids_and_follows_tempo(self):
        # A coincident note and audio clip with the same ID can move independently.
        (self.song / "ping.py").write_text(
            "import numpy as np\ndef process(c):\n"
            "    out = np.zeros(c.frames)\n"
            "    for event in c.events:\n"
            "        if event['midi'][0] == 144: out[event['frame']] = .25\n"
            "    return out\n", encoding="utf8")
        score = self.ws.snapshot()["score"]
        score["clips"]["voice"]["span"] = [24000, 72000]
        score["tracks"]["backing"]["instruments"] = ["ping"]
        score["instruments"] = dict(ping=dict(op="python", source="ping.py"))
        score["notes"] = dict(voice=dict(instrument="ping", span=[{"beat": 1}, {"beat": 2}],
                                         pitch=62, velocity=88))
        start = self.ws.edit(score, actor="test", expected=self.token)
        _, listener = self.listener()
        windows = [dict(note="voice", before=100, after=200), dict(clip="voice", before=100, after=200)]
        listener.listen(dict(windows=windows))
        self.ws.edit([dict(path=["tempo"], value=[[0, 100]])], actor="test", expected=start["token"])
        result, _ = listener.listen(dict(windows=windows[::-1]))
        blocks = result["content"]
        for i, frames in [(0, [23900, 24200]), (3, [28700, 29000])]:
            info = json.loads(blocks[i]["text"])
            self.assertEqual(info["frames"], frames)
            self.assertEqual(info["original_frames"], [23900, 24200])
            self.assertEqual(base64.b64decode(blocks[i+2]["data"]), self.reference(frames))

    def test_batch_checks_every_visit_and_total_duration_before_preview(self):
        _, listener = self.listener(spans=[[0, 1200], [20000, 24 * 48000]])
        fixed = dict(start=0, stop=240)
        follow = dict(clip="voice", after=240)
        invalid = [dict(windows=[]), dict(windows=[fixed] * 65),
                   dict(windows=[dict(visit=2, start=20000, stop=20000 + 8 * 48000)] * 2)]
        invalid.extend(dict(windows=[fixed], **extra) for extra in (fixed, dict(visit=1)))
        for item in (dict(start=0, stop=1201), dict(start=20000, stop=20240), dict(start=True, stop=240),
                     dict(follow, before=1), dict(follow, after=0), dict(follow, note="voice"),
                     dict(follow, **fixed), dict(fixed, visit=True), dict(fixed, target="score/mix"),
                     dict(fixed, start={"beat": 0}), dict(fixed, expected_token=self.token)):
            invalid.append(dict(windows=[fixed, item]))
        with patch("endpin.preview") as preview:
            for args in invalid:
                with self.subTest(args=args), self.assertRaises(ValueError):
                    listener.listen(args)
            preview.assert_not_called()
        listener.listen(dict(windows=[follow]))
        self.ws.edit([dict(path=["clips", "voice", "span"], value=[20000, 68000])],
                     actor="test", expected=self.token)
        with patch("endpin.preview") as preview:
            with self.assertRaises(ValueError):
                listener.listen(dict(windows=[fixed, follow]))
            preview.assert_not_called()

    def test_a_short_reviewed_selection_stays_exact_and_cancellation_discards_the_batch(self):
        plan, listener = self.listener(frames=[555, 795])
        result, _ = listener.listen({})
        self.assertEqual(base64.b64decode(result["content"][1]["data"]), self.reference([555, 795]))
        preview = ep.preview

        def revoked(*args, **kwargs):
            clips = preview(*args, **kwargs)
            plan.revoke()
            return clips

        with patch("endpin.preview", side_effect=revoked), self.assertRaisesRegex(ValueError, "ended"):
            listener.listen(dict(windows=[dict(start=556, stop=700)]))
        self.assertEqual(listener.count, 1)
        self.assertEqual(list(listener.originals), [(555, 795)])

    def test_concurrent_edits_and_unheard_final_changes_are_reported(self):
        plan, listener = self.listener(frames=[71, 5000])
        _, report = listener.listen({})
        plan.progress = report
        render = ep.preview

        def racing_preview(*args, **kwargs):
            self.quieter()
            return render(*args, **kwargs)

        with patch("endpin.preview", side_effect=racing_preview), self.assertRaises(ep.Conflict):
            listener.listen({})
        self.assertIn("did not preview the final edit", plan.summary(self.ws))
        with self.assertRaisesRegex(ValueError, "changed before"):
            Listener(plan.folder).listen({})
