import unittest

from click_latency import measure


class Measurement(unittest.TestCase):
    def test_recovers_known_delays_and_ignores_polarity(self):
        reference = [0.0] * 3000
        received = [0.0] * 3000
        for start, delay in [(100, 70), (1100, 80), (2100, 75)]:
            reference[start] = 0.8
            received[start + delay] = -0.7
        self.assertEqual(measure(reference, received, 1000), [70, 80, 75])

    def test_rejects_missing_clicks_and_ambiguous_spacing(self):
        reference = [0.0] * 1000
        received = [0.0] * 1000
        reference[100] = reference[700] = 1
        received[150] = 1
        with self.assertRaisesRegex(ValueError, 'reference 2'):
            measure(reference, received, 1000)
        reference[400] = 1
        with self.assertRaisesRegex(ValueError, 'farther apart'):
            measure(reference, received, 1000)


if __name__ == '__main__':
    unittest.main()
