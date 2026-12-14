import unittest

import numpy as np

from airlathe.network import Node, run


class NetworkTests(unittest.TestCase):
    def test_callback_and_port_order_survive_native_planning(self):
        calls = []

        def node(name, inputs):
            def record(span, ports):
                calls.append((span.start, name, list(ports)))
                return np.zeros(span.stop - span.start)
            return Node(1, inputs, record)

        graph = {
            "mix": node("mix", {"tap": ("a", 2), "z": "y", "a": "b"}),
            "a": node("a", {}), "b": node("b", {}), "y": node("y", {}),
        }
        signals = run(3, graph)
        self.assertEqual(list(signals), list(graph))
        self.assertEqual(calls, [(start, name, list(graph[name].inputs))
                                 for start in (0, 2) for name in ("y", "b", "a", "mix")])

    def test_delayed_self_loop_and_partial_block(self):
        spans = []
        impulse = np.eye(1, 11)[0]

        def echo(span, ports):
            spans.append((span.start, span.stop))
            return impulse[span] + ports["back"] * -0.5

        result = run(11, {"echo": Node(1, {"back": ("echo", 3)}, echo)})
        self.assertEqual(spans, [(0, 3), (3, 6), (6, 9), (9, 11)])
        self.assertEqual(result["echo"].dtype, np.float64)
        np.testing.assert_array_equal(result["echo"], [[1, 0, 0, -.5, 0, 0, .25, 0, 0, -.125, 0]])

    def test_cross_feedback_and_unaligned_delays(self):
        x = np.arange(34).reshape(2, 17)
        nodes = {
            "right": Node(2, {"in": "left"}, lambda s, p: p["in"][::-1] * .5),
            "left": Node(2, {"fb": ("right", 5), "tap": ("left", 7)},
                         lambda s, p: x[:, s] + p["fb"] - .25 * p["tap"]),
        }
        expected = x.astype(float)
        for t in range(5, 17):
            expected[:, t] += expected[::-1, t-5] * .5
            if t >= 7:
                expected[:, t] -= expected[:, t-7] * .25
        for block in (1, 3, 4, 512):
            with self.subTest(block=block):
                result = run(17, nodes, block=block)
                np.testing.assert_array_equal(result["left"], expected)
                np.testing.assert_array_equal(result["right"], expected[::-1] * .5)

    def test_read_only_local_ports(self):
        def inspect(s, p):
            for block in p.values():
                with self.assertRaises(ValueError):
                    block[0, 0] = 99
                with self.assertRaises(ValueError):
                    block.setflags(write=True)
                self.assertEqual(block.base.size, block.size)
            return p["live"] + p["history"]

        nodes = {
            "sum": Node(1, {"live": "src", "history": ("src", 30)}, inspect),
            "src": Node(1, {}, lambda s, p: np.arange(s.start, s.stop)),
        }
        np.testing.assert_array_equal(run(9, nodes, block=4)["sum"][0], np.arange(9))

    def test_invalid_graph_or_signal(self):
        def unreachable(s, p):
            self.fail("callback executed before graph validation")

        with self.assertRaisesRegex(ValueError, "zero-delay cycle"):
            run(2, {"a": Node(1, {"in": "b"}, unreachable),
                    "b": Node(1, {"in": ("a", 0)}, unreachable)})
        for edge in ("unknown", ("a", -1), ("a", 0.1), ("a", True)):
            with self.subTest(edge=edge), self.assertRaises(ValueError):
                run(4, {"a": Node(1, {"in": edge}, unreachable)})
        for invalid in ([1], [1, np.nan], [[1, 2], [1, 2]]):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                run(2, {"a": Node(1, {}, lambda s, p: invalid)})
