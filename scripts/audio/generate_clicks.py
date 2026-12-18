#!/usr/bin/env python3
"""Generate repeatable test clicks as a mono, 16-bit PCM WAV file."""
import argparse
import math
import struct
import wave


def generate(path, count=10, interval=2.0, rate=48000):
    if not 2 <= count <= 1000 or not 1 <= interval <= 60 or not 8000 <= rate <= 192000:
        raise ValueError('Use 2–1000 clicks, an interval of 1–60 seconds and 8000–192000 Hz')
    spacing = round(interval * rate)
    first = rate // 2
    click_length = max(2, round(rate * 0.005))
    total = first + (count - 1) * spacing + rate
    click = [round(0.8 * 32767 * math.sin(2 * math.pi * 2000 * i / rate)
                   * math.sin(math.pi * i / (click_length - 1)) ** 2)
             for i in range(click_length)]
    silence = bytes(spacing * 2)
    # Exclusive creation prevents silently replacing a recording.
    with open(path, 'xb') as output, wave.open(output, 'wb') as audio:
        audio.setnchannels(1)
        audio.setsampwidth(2)
        audio.setframerate(rate)
        audio.writeframesraw(bytes(first * 2))
        for i in range(count):
            audio.writeframesraw(struct.pack(f'<{len(click)}h', *click))
            if i + 1 < count:
                audio.writeframesraw(silence[:(spacing - click_length) * 2])
        end = total - (first + (count - 1) * spacing + click_length)
        audio.writeframesraw(bytes(end * 2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', help='New WAV file; an existing file is never overwritten')
    parser.add_argument('--count', type=int, default=10)
    parser.add_argument('--interval', type=float, default=2.0, help='Seconds between clicks')
    parser.add_argument('--rate', type=int, default=48000, help='Sample rate in Hz')
    args = parser.parse_args()
    try:
        generate(args.output, args.count, args.interval, args.rate)
    except (ValueError, OSError, wave.Error) as error:
        parser.exit(1, f'{error}\n')
    print(f'Wrote {args.count} clicks to {args.output}')


if __name__ == '__main__':
    main()
