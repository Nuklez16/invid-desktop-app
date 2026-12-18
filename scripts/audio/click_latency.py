#!/usr/bin/env python3
"""Measure loopback delay from a two-channel PCM WAV recording.

Channel 1 is the reference click and channel 2 is the received click. Both
channels must be recorded together by the same device and clock.
"""
import argparse
import statistics
import struct
import wave


def onsets(samples, threshold, gap):
    """Find the first above-threshold sample of each click, ignoring echoes."""
    result = []
    previous = -gap
    for index, sample in enumerate(samples):
        if abs(sample) >= threshold:
            if index - previous >= gap:
                result.append(index)
            previous = index
    return result


def measure(reference, received, rate, max_delay_ms=500, threshold=0.1):
    if rate <= 0 or len(reference) != len(received) or not 0 < threshold <= 1 or max_delay_ms <= 0:
        raise ValueError('Invalid recording or measurement settings')
    gap = max(1, round(rate * 0.05))
    refs = onsets(reference, threshold, gap)
    arrivals = onsets(received, threshold, gap)
    limit = rate * max_delay_ms / 1000
    if len(refs) < 2:
        raise ValueError('Need at least two distinct reference clicks')
    if any(b - a <= limit for a, b in zip(refs, refs[1:])):
        raise ValueError('Reference clicks must be farther apart than the maximum delay')
    offsets = []
    for i, start in enumerate(refs):
        next_ref = refs[i + 1] if i + 1 < len(refs) else len(reference)
        candidates = [p for p in arrivals if start <= p < next_ref and p - start <= limit]
        if len(candidates) != 1:
            raise ValueError(f'Expected one received click after reference {i + 1}; found {len(candidates)}')
        offsets.append((candidates[0] - start) * 1000 / rate)
    return offsets


def read_wav(path):
    with wave.open(str(path), 'rb') as audio:
        if audio.getnchannels() != 2 or audio.getsampwidth() != 2 or audio.getcomptype() != 'NONE':
            raise ValueError('Recording must be uncompressed stereo 16-bit PCM WAV')
        rate = audio.getframerate()
        data = audio.readframes(audio.getnframes())
    pairs = list(struct.iter_unpack('<hh', data))
    return [a / 32768 for a, _ in pairs], [b / 32768 for _, b in pairs], rate


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('recording', help='Stereo WAV: reference left, received right')
    parser.add_argument('--threshold', type=float, default=0.1, help='Absolute sample threshold (0–1; default 0.1)')
    parser.add_argument('--max-delay-ms', type=float, default=500, help='Maximum expected delay (default 500 ms)')
    args = parser.parse_args()
    try:
        left, right, rate = read_wav(args.recording)
        delays = measure(left, right, rate, args.max_delay_ms, args.threshold)
    except (ValueError, OSError, EOFError, wave.Error) as error:
        parser.exit(1, f'{error}\n')
    print(f'{len(delays)} clicks; median {statistics.median(delays):.1f} ms; '
          f'range {min(delays):.1f}–{max(delays):.1f} ms')
    print('Delays (ms): ' + ', '.join(f'{x:.1f}' for x in delays))


if __name__ == '__main__':
    main()
