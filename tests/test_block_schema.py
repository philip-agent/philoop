"""Processor capability declarations must work before any processor code is loaded."""
import unittest

import airlathe as ep


def project(caps):
    return dict(version=1, frames=127, rate=48000, output="fx",
                nodes={"fx": dict(op="python", source="fx.py", capabilities=caps)})


class BlockSchemaTests(unittest.TestCase):
    def test_valid_contracts(self):
        for caps in ({}, {"channels": 1}, {"block": 1}, {"block": 1024, "range": False},
                     {"block": 32, "checkpoint_every": 3, "lookahead": 70, "channels": 2},
                     {"range": True, "event_causal": True, "history": 17, "lookahead": 0},
                     {"range": True, "event_causal": False}):
            with self.subTest(caps=caps):
                self.assertEqual(ep.validate(project(caps)), ["fx"])

    def test_incompatible_contracts(self):
        for caps in ({"range": True, "block": 1}, {"range": False, "lookahead": 0},
                     {"block": 32, "history": 0}, {"block": 32, "event_causal": True},
                     {"event_causal": False}, {"range": True, "event_causal": 1},
                     {"checkpoint_every": 2}, {"range": True, "checkpoint_every": 1},
                     {"block": 32, "checkpoint": 1}):
            with self.subTest(caps=caps), self.assertRaisesRegex(ValueError, "fx"):
                ep.validate(project(caps))

    def test_integer_fields(self):
        for field in ("block", "checkpoint_every", "history", "lookahead", "channels"):
            caps = {"range": True} if field == "history" else {"block": 32}
            values = [False, True, -1, 1.0, None, "1"]
            if field in ("block", "checkpoint_every", "channels"):
                values.append(0)
            for value in values:
                with self.subTest(field=field, value=value), self.assertRaisesRegex(ValueError, field):
                    ep.validate(project({**caps, field: value}))

    def test_schema_discovery(self):
        schema = ep.describe()["schema"]
        caps = schema["$defs"]["python"]["properties"]["capabilities"]
        self.assertEqual(caps["properties"]["event_causal"]["type"], "boolean")
        for field in ("block", "checkpoint_every"):
            self.assertEqual(caps["properties"][field]["type"], "integer")
            self.assertEqual(caps["properties"][field]["minimum"], 1)
        self.assertEqual(caps["dependentRequired"]["checkpoint_every"], ["block"])
