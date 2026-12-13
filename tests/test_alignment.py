"""Synthetic guide channels only. No devices or physical latency assumptions."""

import json
import unittest

import numpy as np

from endpin import calibrate


class CalibrationTests(unittest.TestCase):
    def setUp(self):
        self.rng = np.random.default_rng(7)
        self.reference = self.rng.normal(size=100000)
        self.windows = [[1000, 1512], [48000, 48512], [98000, 98512]]

    def fit(self, recorded):
        return calibrate(self.reference, recorded, windows=self.windows, max_lag=3000)

    def test_fractional_delay_drift_inversion_and_noise(self):
        t = np.arange(len(self.reference))
        y = .2 - .6 * np.interp((t - 123.3) / 1.0001, t, self.reference)
        y += self.rng.normal(0, .01, len(t))
        result = self.fit(y)
        self.assertEqual(json.loads(json.dumps(result, allow_nan=False)), result)
        self.assertEqual(result["polarity"], -1)
        self.assertAlmostEqual(result["offset"], 123.3, delta=.25)
        self.assertAlmostEqual(result["speed"], 1.0001, delta=3e-6)
        self.assertAlmostEqual(result["drift_ppm"], 100, delta=3)
        self.assertLess(result["max_error"], .25)
        self.assertTrue(all(w["correlation"] < -.7 for w in result["windows"]))

    def test_integer_offsets_and_partial_search_at_file_edges(self):
        for delay in (-37, 0, 37):
            y = np.roll(self.reference, delay)
            for limit in (37, 150):
                fit = calibrate(self.reference, y, windows=[[40, 300], [99000, 99960]], max_lag=limit)
                self.assertEqual((fit["offset"], fit["speed"]), (delay, 1.0))
        with self.assertRaisesRegex(ValueError, "no complete"):
            self.fit(self.reference[:50000])

    def test_reject_repetitions_silence_and_unrelated_guides(self):
        repeated = np.tile(self.rng.normal(size=100), 1000)
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            calibrate(repeated, repeated, windows=self.windows, max_lag=300)
        ramp = np.arange(100000.)
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            calibrate(ramp, ramp, windows=self.windows, max_lag=1)
        for recorded in (np.zeros(100000), np.ones(100000), self.rng.normal(size=100000)):
            with self.assertRaises(ValueError):
                self.fit(recorded)
        with self.assertRaises(ValueError):
            calibrate(np.ones(100000), self.reference, windows=self.windows, max_lag=100)

    def test_reject_changes_in_latency_or_polarity(self):
        y = self.reference.copy()
        y[48000:48512] *= -1
        with self.assertRaisesRegex(ValueError, "polarity"):
            self.fit(y)
        y[48010:48522] = self.reference[48000:48512]
        with self.assertRaisesRegex(ValueError, "timing"):
            self.fit(y)
        y = self.reference.copy()
        y[98200:98712] = self.reference[98000:98512]
        with self.assertRaisesRegex(ValueError, "timing"):
            calibrate(self.reference, y, windows=[[97000, 97512], [98000, 98512]], max_lag=500)

    def test_validate_inputs(self):
        x = self.reference
        for windows in ([], None, [[0, 512]], [[30, 50], [40, 100]], [[0, 10], [10, 40]],
                        [[True, 50], [51, 100]], [[0, 64], [100000, 100500]]):
            with self.subTest(windows=windows), self.assertRaises(ValueError):
                calibrate(x, x, windows=windows, max_lag=100)
        for lag in (True, 1., -5, 0):
            with self.assertRaises(ValueError):
                calibrate(x, x, windows=self.windows, max_lag=lag)
        for signal in (x[None, :], [1j], [float("nan")], [float("inf")], []):
            with self.assertRaises(ValueError):
                self.fit(signal)
