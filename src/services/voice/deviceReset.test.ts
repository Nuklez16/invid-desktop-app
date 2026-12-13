import assert from 'node:assert/strict';
import { test } from 'node:test';
import { DEVICE_KEYS_CODE, DEVICE_KEYS_MESSAGE, isDeviceKeyFailure, resetConfirmText, resetDeviceKeys, type ResetSteps } from './deviceReset.ts';

test('unusable device keys are recognised by code, by the native errors, and by an ended page message', () => {
  assert.ok(isDeviceKeyFailure({ code: DEVICE_KEYS_CODE, message: 'x' }));
  assert.ok(isDeviceKeyFailure(new Error('Cannot access this device key. Sign in with the original Windows profile.')));
  assert.ok(isDeviceKeyFailure(new Error('This device key could not be used.')));
  assert.ok(isDeviceKeyFailure(new Error('Protected identity unavailable.')));
  assert.ok(isDeviceKeyFailure({ kind: 'gave_up', message: DEVICE_KEYS_MESSAGE }));
  assert.ok(isDeviceKeyFailure('Protected identity unavailable.'));
  for (const other of [new Error('The server did not answer in time.'), { code: 'banned', message: 'spam' }, null, undefined, 42]) {
    assert.equal(isDeviceKeyFailure(other), false);
  }
});

test('the confirmation names the server and says what stays and what is lost', () => {
  const { title, body, label } = resetConfirmText('Gaming night');
  assert.equal(title, 'Reset keys for this server');
  assert.equal(label, 'Reset keys');
  assert.match(body, /new device on Gaming night/);
  assert.match(body, /Security codes you verified for other people stay/);
  assert.match(body, /readable again only when someone online shares keys/);
});

function steps(overrides: Partial<ResetSteps> = {}) {
  const calls: string[] = [];
  const all: ResetSteps = {
    oldDeviceId: async () => { calls.push('old'); return 'dev_old'; },
    forget: async () => { calls.push('forget'); },
    reconnect: async () => { calls.push('reconnect'); },
    removeDevice: async (id) => { calls.push(`remove ${id}`); },
    ...overrides,
  };
  return { calls, all };
}

test('a reset reads the old device, forgets, reconnects, then removes the old device', async () => {
  const { calls, all } = steps();
  await resetDeviceKeys(all);
  assert.deepEqual(calls, ['old', 'forget', 'reconnect', 'remove dev_old']);
});

test('an unreadable old record still resets, without removing anything', async () => {
  const { calls, all } = steps({ oldDeviceId: async () => { throw new Error('damaged'); } });
  await resetDeviceKeys(all);
  assert.deepEqual(calls, ['forget', 'reconnect']);
});

test('a refused removal of the old device is not a failed reset', async () => {
  const { calls, all } = steps({ removeDevice: async () => { throw new Error('That device is connected right now.'); } });
  await resetDeviceKeys(all);
  assert.deepEqual(calls, ['old', 'forget', 'reconnect']);
});

test('a failed reconnect is passed on, after the keys were forgotten, and nothing is removed', async () => {
  const { calls, all } = steps({ reconnect: async () => { calls.push('reconnect'); throw new Error('offline'); } });
  await assert.rejects(resetDeviceKeys(all), /offline/);
  assert.deepEqual(calls, ['old', 'forget', 'reconnect']);
});
