"""Discover the JSON schema through the Python API."""
import unittest

import airlathe as ep


class BlockSchemaTests(unittest.TestCase):
    def test_schema_discovery(self):
        schema = ep.describe()["schema"]
        caps = schema["$defs"]["python"]["properties"]["capabilities"]
        self.assertEqual(caps["properties"]["event_causal"]["type"], "boolean")
        for field in ("block", "checkpoint_every"):
            self.assertEqual(caps["properties"][field]["type"], "integer")
            self.assertEqual(caps["properties"][field]["minimum"], 1)
        self.assertEqual(caps["dependentRequired"]["checkpoint_every"], ["block"])
