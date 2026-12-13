import assert from 'node:assert/strict';
import test from 'node:test';
import { ALERT_WINDOW_MS, ALERTS_PER_CHANNEL, PendingAlerts } from './pendingAlerts.ts';

const message = (id: number, channelId = 'c') => ({ id, channelId });

test('a message held before its key is taken once, per channel, within the window', () => {
  let now = 1_000;
  const alerts = new PendingAlerts(() => now);
  alerts.hold(message(1));
  alerts.hold(message(2, 'other'));
  now += ALERT_WINDOW_MS - 1;
  alerts.hold(message(3));
  assert.deepEqual(alerts.take('c').map(item => item.message.id), [1, 3]);
  assert.deepEqual(alerts.take('c'), []);
  now += 2;
  assert.deepEqual(alerts.take('other'), [], 'past the window it no longer notifies');
});

test('held again, a message keeps its first arrival, and edits or deletes forget it', () => {
  let now = 0;
  const alerts = new PendingAlerts(() => now);
  alerts.hold(message(1));
  alerts.hold(message(2));
  alerts.forget('c', 2);
  const [first] = alerts.take('c');
  assert.equal(first.message.id, 1);
  alerts.hold(first.message, first.at);
  now = ALERT_WINDOW_MS + 1;
  assert.deepEqual(alerts.take('c'), []);
});

test('only the newest messages are held', () => {
  const alerts = new PendingAlerts(() => 0);
  for (let id = 1; id <= ALERTS_PER_CHANNEL + 5; id++) alerts.hold(message(id));
  const ids = alerts.take('c').map(item => item.message.id);
  assert.equal(ids.length, ALERTS_PER_CHANNEL);
  assert.equal(ids[0], 6);
});
