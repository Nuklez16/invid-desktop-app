import assert from 'node:assert/strict';
import { test } from 'node:test';
import { describeStats } from './developerStats.ts';

const healthy = {
  packetsSent: 1000, lostSent: 2, packetsReceived: 2000, lostReceived: 0, voiceBitrate: 64000,
  rttMs: 24, jitterTargetMs: 27, concealmentRequests: 3, maxAudioTickUs: 450,
  lateTicks: 2, mostBlocksPerTick: 2, fecLossPercent: 5, frameMs: 10, timer1ms: 1, audioPriority: 1,
};

test('a healthy connection reads in words with units and no warnings', () => {
  const lines = describeStats(healthy);
  const value = (key: string) => lines.find((line) => line.key === key)?.value;
  assert.equal(value('rttMs'), '24 ms');
  assert.equal(value('voiceBitrate'), '64 kbps');
  assert.equal(value('maxAudioTickUs'), '0.5 ms');
  assert.equal(value('packetsSent'), '1,000 (0.2% lost)');
  assert.equal(value('timer1ms'), 'Yes');
  assert.deepEqual(lines.filter((line) => line.warn).map((line) => line.key), []);
  assert.ok(lines.every((line) => line.hint.length > 0));
});

test('trouble is flagged: a coarse timer, slow ticks, loss, no priority', () => {
  const lines = describeStats({ ...healthy, lateTicks: 190, mostBlocksPerTick: 8, maxAudioTickUs: 6000, lostSent: 120, timer1ms: 0, audioPriority: 0 });
  assert.deepEqual(lines.filter((line) => line.warn).map((line) => line.key).sort(), ['audioPriority', 'lateTicks', 'maxAudioTickUs', 'mostBlocksPerTick', 'packetsSent', 'timer1ms']);
});

test('only figures that are present are listed: no Windows-only lines elsewhere', () => {
  const lines = describeStats({ packetsSent: 0, lostSent: 0, packetsReceived: 0, lostReceived: 0, voiceBitrate: 0 });
  assert.deepEqual(lines.map((line) => line.key), ['voiceBitrate', 'packetsSent', 'packetsReceived']);
  assert.equal(lines[0].value, 'Microphone closed');
});
