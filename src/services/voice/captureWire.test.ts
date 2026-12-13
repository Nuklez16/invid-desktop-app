import assert from 'node:assert/strict';
import { test } from 'node:test';
import { parseCaptureMessage, planarAt, shareBitrate, shareBox, shareSummary, thumbnailBytes } from './captureWire.ts';

function message(type: number, header: number[], body: Uint8Array): ArrayBuffer {
  const bytes = new Uint8Array(1 + header.length + body.length);
  bytes[0] = type;
  bytes.set(header, 1);
  bytes.set(body, 1 + header.length);
  return bytes.buffer;
}

const u32 = (value: number) => [value & 255, (value >>> 8) & 255, (value >>> 16) & 255, (value >>> 24) & 255];

test('a video frame gives its size, timestamp and I420 pixels', () => {
  const pixels = new Uint8Array(4 * 2 * 1.5).map((_, index) => index);
  const timestamp = [0x40, 0x42, 0x0f, 0, 0, 0, 0, 0]; // 1 000 000 µs
  const parsed = parseCaptureMessage(message(1, [...u32(4), ...u32(2), ...timestamp], pixels));
  assert.ok(parsed?.type === 'video');
  assert.equal(parsed.width, 4);
  assert.equal(parsed.height, 2);
  assert.equal(parsed.timestamp, 1_000_000);
  assert.deepEqual([...parsed.data], [...pixels]);
});

test('a video frame shorter than its size says is skipped', () => {
  const header = [...u32(4), ...u32(2), 0, 0, 0, 0, 0, 0, 0, 0];
  assert.equal(parseCaptureMessage(message(1, header, new Uint8Array(11))), null);
  assert.equal(parseCaptureMessage(message(1, [...u32(0), ...u32(2), 0, 0, 0, 0, 0, 0, 0, 0], new Uint8Array(12))), null);
});

test('audio gives its rate, channels and samples, read little endian at an odd offset', () => {
  const floats = new Float32Array([0.5, -0.25, 1, 0]);
  const body = new Uint8Array(16);
  const view = new DataView(body.buffer);
  floats.forEach((value, index) => view.setFloat32(index * 4, value, true));
  const parsed = parseCaptureMessage(message(2, [...u32(48_000), 2], body));
  assert.ok(parsed?.type === 'audio');
  assert.equal(parsed.sampleRate, 48_000);
  assert.equal(parsed.channels, 2);
  assert.deepEqual([...parsed.samples], [0.5, -0.25, 1, 0]);
  // Three samples do not divide into two channels.
  assert.equal(parseCaptureMessage(message(2, [...u32(48_000), 2], body.slice(0, 12))), null);
});

test('ended carries its reason; unknown and empty messages are skipped', () => {
  const parsed = parseCaptureMessage(message(3, [], new TextEncoder().encode('The window was closed.')));
  assert.deepEqual(parsed, { type: 'ended', reason: 'The window was closed.' });
  assert.deepEqual(parseCaptureMessage(message(3, [], new Uint8Array())), { type: 'ended', reason: '' });
  assert.equal(parseCaptureMessage(message(9, [], new Uint8Array(4))), null);
  assert.equal(parseCaptureMessage(new ArrayBuffer(0)), null);
});

test('bitrates scale from 4 Mbps at 1080p and 30 frames', () => {
  assert.equal(shareBitrate(1080, 30), 4_000_000);
  assert.equal(shareBitrate(720, 30), 2_500_000);
  assert.equal(shareBitrate(1080, 60), 6_000_000);
  assert.ok(shareBitrate(720, 15) < shareBitrate(720, 30));
  assert.ok(shareBitrate(1080, 15) < shareBitrate(1080, 30));
  assert.deepEqual(shareBox(720), { width: 1280, height: 720 });
  assert.deepEqual(shareBox(1080), { width: 1920, height: 1080 });
  assert.equal(shareSummary({ height: 1080, fps: 30, audio: false }), '1080p · 30 fps · no audio');
});

test('interleaved PCM splits into channels, resampled when the rate differs', () => {
  const same = planarAt(new Float32Array([1, -1, 2, -2]), 2, 48_000, 48_000);
  assert.deepEqual(same.map((plane) => [...plane]), [[1, 2], [-1, -2]]);
  const up = planarAt(new Float32Array([0, 1]), 1, 24_000, 48_000);
  assert.deepEqual([...up[0]], [0, 0.5, 1, 1]);
});

test('thumbnails arrive as byte arrays or buffers', () => {
  assert.deepEqual([...thumbnailBytes([255, 216])!], [255, 216]);
  assert.deepEqual([...thumbnailBytes(new Uint8Array([1, 2]).buffer)!], [1, 2]);
  assert.equal(thumbnailBytes(null), null);
  assert.equal(thumbnailBytes([]), null);
});
