import assert from 'node:assert/strict';
import { test } from 'node:test';
import { bytesEqual } from './codec.ts';
import { createDevice, signBundle } from './device.ts';
import { newEpochSecret } from './keys.ts';
import { accountKeyOf, E2eeStore, memoryBackend, serverKeyOf } from './store.ts';

const server = serverKeyOf('voice.example', 7000);

test('device persists per server and account, encrypted at rest', async () => {
  const backend = memoryBackend();
  const store = new E2eeStore(backend);
  const d = await store.deviceFor(server, 12);
  assert.deepEqual(await store.deviceFor(server, 12), d);
  assert.deepEqual(await new E2eeStore(backend).loadDevice(accountKeyOf(server, 12)), d);
  const raw = (await backend.get('devices', accountKeyOf(server, 12))) as { iv: Uint8Array; ct: Uint8Array };
  assert.ok(raw.ct instanceof Uint8Array);
  assert.equal(JSON.stringify(raw).includes(d.bundle.mlkem.slice(0, 20)), false);
  const key = (await backend.get('meta', 'wrap-key')) as CryptoKey;
  assert.equal(key.extractable, false);
  // A different account on the same server gets a device of its own, and the first keeps its.
  const other = await store.deviceFor(server, 13);
  assert.notEqual(other.bundle.deviceId, d.bundle.deviceId);
  assert.deepEqual(await store.deviceFor(server, 12), d);
  assert.deepEqual(await store.deviceFor(server, 13), other);
  assert.equal(await store.loadDevice('other:1'), null);
});

test('epoch secrets of one account are not read by another on the same computer', async () => {
  const store = new E2eeStore(memoryBackend());
  const secret = newEpochSecret();
  await store.saveEpochSecret(accountKeyOf(server, 12), 'text', 'ch_x', 1, secret);
  assert.ok(bytesEqual((await store.loadEpochSecret(accountKeyOf(server, 12), 'text', 'ch_x', 1))!, secret));
  assert.equal(await store.loadEpochSecret(accountKeyOf(server, 13), 'text', 'ch_x', 1), null);
});

test('a device and epochs stored under the server alone move to their account on first load', async () => {
  const backend = memoryBackend();
  const store = new E2eeStore(backend);
  // As an older version stored them.
  const old = createDevice(12);
  await store.saveDevice(server, old);
  const secret = newEpochSecret();
  await store.saveEpochSecret(server, 'text', 'ch_x', 3, secret);

  // Another account connecting first leaves them alone.
  const other = await store.deviceFor(server, 13);
  assert.notEqual(other.bundle.deviceId, old.bundle.deviceId);
  assert.deepEqual(await store.loadDevice(server), old);
  assert.equal(await store.loadEpochSecret(accountKeyOf(server, 13), 'text', 'ch_x', 3), null);

  // The account they belong to takes them over.
  assert.deepEqual(await store.deviceFor(server, 12), old);
  assert.deepEqual(await store.loadDevice(accountKeyOf(server, 12)), old);
  assert.equal(await store.loadDevice(server), null);
  assert.ok(bytesEqual((await store.loadEpochSecret(accountKeyOf(server, 12), 'text', 'ch_x', 3))!, secret));
  assert.equal(await store.loadEpochSecret(server, 'text', 'ch_x', 3), null);
  assert.deepEqual(await backend.keys('epochs', `${server}\0text\0`), []);
});

test('records cannot be moved between slots', async () => {
  const backend = memoryBackend();
  const store = new E2eeStore(backend);
  await store.saveEpochSecret(server, 'text', 'ch_x', 1, newEpochSecret());
  await store.saveEpochSecret(server, 'text', 'ch_x', 2, newEpochSecret());
  const keys = await backend.keys('epochs', '');
  await backend.put('epochs', keys[1], await backend.get('epochs', keys[0]));
  await assert.rejects(store.loadEpochSecret(server, 'text', 'ch_x', 2));
});

test('epoch secrets round trip and list in order', async () => {
  const store = new E2eeStore(memoryBackend());
  const s = newEpochSecret();
  for (const e of [10, 2, 1]) await store.saveEpochSecret(server, 'text', 'ch_x', e, e === 2 ? s : newEpochSecret());
  await store.saveEpochSecret(server, 'text', 'ch_xy', 5, newEpochSecret());
  assert.ok(bytesEqual((await store.loadEpochSecret(server, 'text', 'ch_x', 2))!, s));
  assert.equal(await store.loadEpochSecret(server, 'voice', 'ch_x', 2), null);
  assert.deepEqual(await store.listEpochs(server, 'text', 'ch_x'), [1, 2, 10]);
});

test('pinning: first use is silent, new or changed devices are flagged', async () => {
  const store = new E2eeStore(memoryBackend());
  const a1 = createDevice(5);
  const a2 = createDevice(5);
  const b1 = createDevice(6);
  const first = await store.pin(server, [a1.bundle, b1.bundle]);
  assert.equal(first.added.length, 2);
  assert.equal(first.changed, false);

  const same = await store.pin(server, [a1.bundle, b1.bundle]);
  assert.deepEqual([same.added.length, same.replaced.length, same.changed], [0, 0, false]);

  const added = await store.pin(server, [a1.bundle, a2.bundle]);
  assert.deepEqual(added.added, [a2.bundle]);
  assert.equal(added.changed, true);
  assert.deepEqual(added.changedUsers, [5]);

  // Same deviceId, different keys (signed by the new key): flagged as replaced.
  const evil = createDevice(6);
  const rekeyed = signBundle({ ...evil.bundle, deviceId: b1.bundle.deviceId }, evil.secrets.ed25519);
  const r = await store.pin(server, [rekeyed]);
  assert.deepEqual(r.replaced, [rekeyed]);
  assert.deepEqual(await store.pinned(server, 6), [b1.bundle]);
  assert.equal(r.changed, true);

  const bad = await store.pin(server, [{ ...createDevice(7).bundle, userId: 8 }]);
  assert.equal(bad.invalid, 1);
  assert.equal((await store.pinned(server, 5)).length, 2);
});

test('forgetting an account after leaving deletes only its device and epoch secrets', async () => {
  const store = new E2eeStore(memoryBackend());
  const mine = await store.deviceFor(server, 1);
  const neighbour = await store.deviceFor(server, 12);
  const elsewhere = await store.deviceFor(serverKeyOf('other.example', 7000), 1);
  for (const account of [accountKeyOf(server, 1), accountKeyOf(server, 12)]) {
    await store.saveEpochSecret(account, 'text', 'ch_x', 1, newEpochSecret());
  }
  await store.forgetAccount(server, 1);
  assert.equal(await store.loadDevice(accountKeyOf(server, 1)), null);
  assert.equal(await store.loadEpochSecret(accountKeyOf(server, 1), 'text', 'ch_x', 1), null);
  // User 12 on the same server, and user 1 on another server, keep theirs.
  assert.deepEqual(await store.deviceFor(server, 12), neighbour);
  assert.ok(await store.loadEpochSecret(accountKeyOf(server, 12), 'text', 'ch_x', 1));
  assert.deepEqual(await store.deviceFor(serverKeyOf('other.example', 7000), 1), elsewhere);
  // Coming back makes a new device.
  assert.notEqual((await store.deviceFor(server, 1)).bundle.deviceId, mine.bundle.deviceId);
});

test('a reset finds the old device ID without its keys, and forgetting also clears a legacy record of that account', async () => {
  const backend = memoryBackend();
  const store = new E2eeStore(backend);
  const mine = await store.deviceFor(server, 1);
  assert.equal(await store.storedDeviceId(server, 1), mine.bundle.deviceId);
  assert.equal(await store.storedDeviceId(server, 2), null);
  // A damaged record reads as none, rather than failing the reset.
  await backend.put('devices', accountKeyOf(server, 3), { iv: new Uint8Array(12), ct: new Uint8Array(40) });
  assert.equal(await store.storedDeviceId(server, 3), null);
  // A legacy record (under the server alone) of this account is found, and goes with the account.
  const other = serverKeyOf('legacy.example', 7000);
  const legacy = createDevice(5);
  await store.saveDevice(other, legacy);
  assert.equal(await store.storedDeviceId(other, 5), legacy.bundle.deviceId);
  await store.forgetAccount(other, 5);
  assert.equal(await store.loadDevice(other), null);
  // One of another account stays.
  const theirs = createDevice(6);
  await store.saveDevice(other, theirs);
  await store.forgetAccount(other, 5);
  assert.deepEqual(await store.loadDevice(other), theirs);
});
