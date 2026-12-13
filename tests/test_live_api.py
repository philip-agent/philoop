"""Exercise the controller with a pipe peer. No native build or audio hardware required."""

import json
import subprocess
import sys
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch

from airlathe import transport
from airlathe.__main__ import cli, dispatch


GRAPH = {"nodes": {"amp": {"op": "control", "value": .1}, "second": {"op": "abs", "input": "amp"}},
         "outputs": ["amp", "second"]}

# Use real OS pipes for backpressure and EOF. Deliberately omit a reply
# for "end" so command completion races the final report deterministically.
PEER = """
import json, sys, time
request = json.loads(sys.stdin.readline())
print("x" * 262144, file=sys.stderr)
if request["mode"] == "fail":
    sys.exit("startup failed")
if request["mode"] == "slow":
    first = sys.stdin.read(1)
    time.sleep(.9)
    cmd = json.loads(first + sys.stdin.readline())
    print(json.dumps({"reply": {"op": cmd["op"]}}))
    if cmd["op"] != "replace" or sys.stdin.readline().strip() != "stop":
        sys.exit("expected replacement followed by stop")
if request["mode"] == "bad_reply":
    sys.stdin.readline()
    print(json.dumps({"reply": 4}))
if request["mode"] == "missing":
    sys.stdin.readline()
    sys.exit(0)
if request["mode"] == "cut":
    sys.stdin.read(1)
if request["mode"] == "interactive":
    for line in sys.stdin:
        if line.strip() == "stop":
            break
        cmd = json.loads(line)
        if cmd.get("node") == "end":
            break
        if cmd.get("node") == "invalid":
            print(json.dumps({"error": "bad node"}))
        else:
            print(json.dumps({"reply": cmd}))
print(json.dumps({"mode": request["mode"], "payload": "y" * 262144}))
"""


class ControllerTests(unittest.TestCase):
    def start(self, mode="interactive", *, graph=True):
        popen = subprocess.Popen

        def launch(cmd, **kwargs):
            self.assertEqual(cmd, ["peer", "run"])
            return popen([sys.executable, "-u", "-c", PEER], **kwargs)

        request = {"mode": mode}
        if graph:
            request["graph"] = GRAPH
        with patch.object(transport, "_binary", return_value="peer"), \
                patch.object(subprocess, "Popen", launch):
            return transport.Session(request)

    def test_concurrent_commands_keep_their_replies_and_share_final_report(self):
        session = self.start()
        self.addCleanup(session.stop, timeout=5)
        with self.assertRaisesRegex(RuntimeError, "bad node"):
            session.set("invalid", 0)
        with ThreadPoolExecutor(5) as pool:
            waiting = pool.submit(session.wait, timeout=10)
            edits = list(pool.map(lambda value: session.set("amp", value), range(64)))
            self.assertEqual([reply["value"] for reply in edits], list(range(64)))
            report = session.stop(timeout=5)
            self.assertEqual(report, waiting.result())
        self.assertEqual(session.stop(), report)
        self.assertEqual(session.wait(), report)
        with self.assertRaises(RuntimeError):
            session.status()

    def test_end_during_command_preserves_report(self):
        session = self.start()
        with self.assertRaises(RuntimeError):
            session.read_tap("end")
        self.assertEqual(session.wait(timeout=5)["mode"], "interactive")
        # The peer exits with a report while most of the edit is still in flight.
        session = self.start("cut")
        with self.assertRaises(RuntimeError):
            session.replace({"payload": "x" * (2 * 1024 * 1024)})
        self.assertEqual(session.wait(timeout=5)["mode"], "cut")

    def test_controller_eof_allows_completion(self):
        session = self.start()
        session._proc.stdin.close()
        self.assertEqual(session.stop(timeout=5)["mode"], "interactive")

    def test_backpressure_bounds_command_and_stop_without_reordering(self):
        session = self.start("slow")
        self.addCleanup(session.stop, timeout=5)
        # The peer reads a single byte then pauses with a full OS pipe.
        writing = threading.Event()
        write = session._proc.stdin.write

        def observe(data):
            writing.set()
            return write(data)

        with patch.object(transport, "_COMMAND_TIMEOUT", .2), \
                patch.object(session._proc.stdin, "write", observe), ThreadPoolExecutor(1) as pool:
            edit = pool.submit(session.replace, {"payload": "x" * (2 * 1024 * 1024)})
            self.assertTrue(writing.wait(timeout=5))
            start = time.monotonic()
            with self.assertRaises(subprocess.TimeoutExpired):
                session.stop(timeout=.06)
            with self.assertRaisesRegex(TimeoutError, "Live graph command timed out"):
                edit.result(timeout=2)
            self.assertLess(time.monotonic() - start, .7)
        with self.assertRaises(RuntimeError):
            session.status()
        self.assertEqual(session.wait(timeout=5)["mode"], "slow")
        self.assertFalse(session._graph.reader.is_alive())
        self.assertFalse(session._graph.writer.is_alive())

    def test_protocol_failure_or_missing_report_wakes_command(self):
        for mode, error in (("bad_reply", "invalid audio process response"),
                            ("missing", "missing final Live report")):
            with self.subTest(mode=mode):
                session = self.start(mode)
                with self.assertRaisesRegex(RuntimeError, error):
                    session.status()
                with self.assertRaisesRegex(RuntimeError, error):
                    session.wait(timeout=5)

    def test_large_output_and_startup_errors_without_polling(self):
        for graph in (True, False):
            with self.subTest(graph=graph):
                session = self.start("finite", graph=graph)
                self.assertEqual(len(session.wait(timeout=5)["payload"]), 262144)
                failed = self.start("fail", graph=graph)
                for _ in range(2):
                    with self.assertRaisesRegex(RuntimeError, "startup failed"):
                        failed.wait(timeout=5)


class LiveCliTests(unittest.TestCase):
    def request(self, args, graph=GRAPH):
        parsed = cli().parse_args(args.split())
        with patch.object(Path, "read_bytes", return_value=json.dumps(graph).encode()), \
                patch.object(transport, "Session") as session:
            dispatch(vars(parsed))
        return session.call_args.args[0]

    def test_graph_file_and_repeatable_taps(self):
        for command in ("perform patch.json --frames 5", "play in.wav --graph patch.json",
                        "record take.wav --frames 5 --graph patch.json",
                        "rehearse in.wav take.wav --monitor-file mix.wav --graph patch.json"):
            with self.subTest(command=command):
                request = self.request(command + " --tap amp --tap second")
                self.assertEqual(request["mode"], command.split()[0])
                self.assertEqual(request["graph"], GRAPH)
                self.assertEqual(request["taps"], ["amp", "second"])
                self.assertEqual(request["monitor_gain"], 0)
                self.assertEqual(request["backing_gain"], 1)
        legacy = self.request("rehearse in.wav take.wav --monitor-file mix.wav")
        self.assertNotIn("graph", legacy)
        self.assertNotIn("taps", legacy)
        self.assertEqual(legacy["monitor_gain"], 1)

    def test_invalid_routing_fails_before_start(self):
        for command in ("rehearse in.wav take.wav --graph patch.json",
                        "play in.wav --tap amp", "play in.wav --graph patch.json --gain .5",
                        "record take.wav --frames 5 --graph patch.json --monitor-gain 1"):
            with self.subTest(command=command), self.assertRaises(ValueError):
                self.request(command)
        with self.assertRaises(ValueError):
            self.request("play in.wav --graph patch.json", graph=None)
