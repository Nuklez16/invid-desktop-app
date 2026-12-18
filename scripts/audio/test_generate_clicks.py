import struct
import tempfile
import unittest
import wave
from pathlib import Path

from click_latency import measure
from generate_clicks import generate


class GenerateClicks(unittest.TestCase):
    def test_generated_clicks_measure_known_delay(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'clicks.wav'
            generate(path, count=3, interval=2, rate=8000)
            with wave.open(str(path), 'rb') as audio:
                self.assertEqual((audio.getnchannels(), audio.getsampwidth(), audio.getframerate()), (1, 2, 8000))
                data = audio.readframes(audio.getnframes())
            samples = [x[0] / 32768 for x in struct.iter_unpack('<h', data)]
            delay = 800  # 100 ms at 8 kHz
            received = [0.0] * delay + samples[:-delay]
            self.assertEqual(measure(samples, received, 8000), [100, 100, 100])
            with self.assertRaises(FileExistsError):
                generate(path)

    def test_invalid_options_are_rejected(self):
        with self.assertRaises(ValueError):
            generate('/unused', count=1)
        with self.assertRaises(ValueError):
            generate('/unused', interval=0.5)


if __name__ == '__main__':
    unittest.main()
