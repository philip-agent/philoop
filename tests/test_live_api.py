"""Python binding boundaries for Rust-controlled Live sessions."""

import gc
import subprocess
import unittest
from pathlib import Path
from unittest.mock import patch

from airlathe import transport


class BindingTests(unittest.TestCase):
    def test_interrupt_requests_graceful_stop_and_releases_binding(self):
        calls = []

        def request(message):
            calls.append(message)
            if message.get("control") == "wait":
                raise KeyboardInterrupt
            if message.get("control") == "stop":
                return {"mode": "rehearse", "stopped": True}
            return True

        with patch.object(transport, "_binary", return_value="unused"), \
                patch.object(transport._native, "invoke", request):
            result = transport.rehearse(Path("src.wav"), Path("dry.wav"))
            self.assertTrue(result["stopped"])
            gc.collect()
            self.assertEqual([msg.get("control") for msg in calls], [None, "wait", "stop", "release"])
            self.assertEqual(len({msg["token"] for msg in calls}), 1)
            self.assertEqual(calls[0]["source"], "src.wav")

    def test_python_type_checks_precede_any_launch(self):
        with patch.object(transport._native, "invoke", side_effect=AssertionError("unexpected launch")):
            with self.assertRaisesRegex(ValueError, "string keys"):
                transport.rehearse("src.wav", "dry.wav", graph={"nodes": {1: {}}})
            with self.assertRaisesRegex(ValueError, "taps must be a list"):
                transport.rehearse("src.wav", "dry.wav", taps=("x",))
            with self.assertRaisesRegex(ValueError, "effects requires"):
                transport.rehearse("src.wav", "dry.wav", effects=({"op": "python"},))

    def test_controller_timeouts_have_distinct_exception_types(self):
        def request(message):
            return message.get("control") in (None, "release")

        with patch.object(transport, "_binary", return_value="unused"), \
                patch.object(transport._native, "invoke", request):
            session = transport.Session({"mode": "rehearse"})
            with self.assertRaisesRegex(TimeoutError, "Live graph command timed out"):
                session.status()
            with self.assertRaises(subprocess.TimeoutExpired):
                session.wait(timeout=.01)
            del session
            gc.collect()
