import assert from 'node:assert/strict';
import { test } from 'node:test';
import { shareBitrate, shareBox, shareSummary, thumbnailBytes } from './captureWire.ts';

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

test('thumbnails arrive as base64', () => {
  assert.deepEqual([...thumbnailBytes('/9gB')!], [255, 216, 1]);
  assert.equal(thumbnailBytes('not base64!'), null);
  assert.equal(thumbnailBytes(''), null);
  assert.equal(thumbnailBytes(null), null);
  assert.equal(thumbnailBytes([255, 216]), null);
});
