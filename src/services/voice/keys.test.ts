// KeyManager against an in-memory store and a scripted server: run with
// `node --test src/services/voice/keys.test.ts` (or `npm run test:unit` once
// its pattern takes in src/services/voice/*.test.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { deriveAesKey, newEpochSecret } from './e2ee/keys.ts';
import { sealMessage } from './e2ee/message.ts';
import { unb64 } from './e2ee/codec.ts';
import { sha384 } from './e2ee/primitives.ts';
import { createDevice } from './e2ee/device.ts';
import { E2eeStore, memoryBackend, accountKeyOf } from './e2ee/store.ts';
import type { DeviceBundle, Sealed } from './e2ee/types.ts';
import { KeyManager, UNSHARED_AFTER_MS, type KeyHost } from './keys.ts';

function host(overrides: Partial<KeyHost> = {}) {
  const requests: string[] = [];
  const own: number[] = [];
  const made: KeyHost = {
    async request<T>(op: string): Promise<T> {
      requests.push(op);
      if (op === 'e2ee.keys') return { latest: 0, epochs: [] } as T;
      if (op === 'e2ee.commit') return { created: true, stored: [] } as T;
      return {} as T;
    },
    keysChanged: () => undefined,
    textKeys: () => undefined,
    historyChanged: () => undefined,
    ownDevicesAdded: (count) => void own.push(count),
    ...overrides,
  };
  return { made, requests, own };
}

const sealedAt = (epoch: number, device: string): Sealed => ({ epoch, iv: 'aXZpdml2aXZpdml2', device } as unknown as Sealed);

test('a message whose key never comes is given up on after a while, and not asked for again', async (t) => {
  const { made, requests } = host();
  const keys = new KeyManager(made, new E2eeStore(memoryBackend()));
  await keys.start('Voice.Example', 9987, 1);
  let now = 1_000_000;
  t.mock.method(Date, 'now', () => now);

  assert.deepEqual(await keys.open('ch_x', 10, 2, sealedAt(4, 'dev_other')), { status: 'waiting' });
  assert.equal(requests.filter((op) => op === 'e2ee.keys').length, 1);

  now += UNSHARED_AFTER_MS - 1;
  assert.deepEqual(await keys.open('ch_x', 10, 2, sealedAt(4, 'dev_other')), { status: 'waiting' });

  now += 1;
  const asked = requests.length;
  assert.deepEqual(await keys.open('ch_x', 10, 2, sealedAt(4, 'dev_other')), { status: 'failed', reason: 'unshared' });
  now += 60_000;
  assert.deepEqual(await keys.open('ch_x', 11, 2, sealedAt(4, 'dev_other')), { status: 'failed', reason: 'unshared' });
  assert.equal(requests.length, asked, 'no more key requests for an epoch given up on');

  // A reconnect keeps the verdict (one sync is the retry), a new account starts afresh.
  await keys.start('voice.example', 9987, 1);
  assert.deepEqual(await keys.open('ch_x', 10, 2, sealedAt(4, 'dev_other')), { status: 'failed', reason: 'unshared' });
  await keys.start('voice.example', 9987, 7);
  assert.deepEqual(await keys.open('ch_x', 10, 2, sealedAt(4, 'dev_other')), { status: 'waiting' });
});

test('a new device on this person\'s own account is reported once, this computer\'s never', async () => {
  const { made, own } = host();
  const store = new E2eeStore(memoryBackend());
  const keys = new KeyManager(made, store);
  const mine = await keys.start('voice.example', 9987, 1);
  const laptop = createDevice(1).bundle;
  const friend = createDevice(2).bundle;

  // First sight of the account (and this computer joining the list) is silent.
  await keys.setDevices([laptop, friend]);
  await keys.setDevices([mine, laptop, friend]);
  assert.deepEqual(own, []);

  const phone = createDevice(1).bundle;
  await keys.setDevices([mine, laptop, phone, friend]);
  assert.deepEqual(own, [1]);
  await keys.setDevices([mine, laptop, phone, friend]);
  assert.deepEqual(own, [1]);
  assert.deepEqual(keys.ownDevices().map((device) => device.deviceId).sort(), [mine.deviceId, laptop.deviceId, phone.deviceId].sort());
});

test('two accounts on one computer get a device each', async () => {
  const store = new E2eeStore(memoryBackend());
  const first = await new KeyManager(host().made, store).start('voice.example', 9987, 1);
  const second = await new KeyManager(host().made, store).start('voice.example', 9987, 2);
  const again = await new KeyManager(host().made, store).start('voice.example', 9987, 1);
  assert.notEqual(first.deviceId, second.deviceId);
  assert.equal(again.deviceId, first.deviceId);
});

test('old voice key requests cannot create an archive key', async () => {
  const { made, requests } = host();
  const keys = new KeyManager(made, new E2eeStore(memoryBackend()));
  const mine = await keys.start('voice.example', 9987, 1);
  await keys.rekey('voice', 'ch_voice', 1, [mine.deviceId]);
  assert.deepEqual(requests, []);
});

test('reconnecting invalidates pending roster approval and checks the current device keys', async () => {
  const keys = new KeyManager(host().made, new E2eeStore(memoryBackend()));
  const mine = await keys.start('voice.example', 9987, 1);
  const friend = createDevice(2).bundle;
  const member = (bundle: DeviceBundle) => ({
    device: bundle.deviceId, user: bundle.userId, signingKey: bundle.ed25519,
  });
  const roster = [member(mine), member(friend)];
  await keys.setDevices([mine, friend]);
  assert.equal((await keys.approveRoster(roster)).device, mine.deviceId);

  const pending = keys.approveRoster(roster);
  keys.stop();
  await assert.rejects(pending, { code: 'identity' });

  await keys.start('voice.example', 9987, 1);
  await keys.setDevices([mine, friend]);
  const mismatched = { ...member(friend), signingKey: mine.ed25519 };
  await assert.rejects(keys.approveRoster([member(mine), mismatched]), { code: 'identity' });
  assert.equal((await keys.approveRoster(roster)).device, mine.deviceId);
});

test('a slow devices list never replaces a newer one', async () => {
  const backend = memoryBackend();
  const store = new E2eeStore(backend);
  const keys = new KeyManager(host().made, store);
  const mine = await keys.start('voice.example', 9987, 1);
  const old = createDevice(1).bundle;
  const newer = createDevice(1).bundle;
  const slow = keys.setDevices([mine, old]);
  const fast = keys.setDevices([mine, newer]);
  await Promise.all([slow, fast]);
  assert.deepEqual(keys.ownDevices().map((device) => device.deviceId).sort(), [mine.deviceId, newer.deviceId].sort());
});

test('verified device changes require comparison of the current account code, even after reconnect', async () => {
  const store = new E2eeStore(memoryBackend());
  const keys = new KeyManager(host().made, store);
  const mine = await keys.start('voice.example', 9987, 1);
  const friend = createDevice(2).bundle;
  const second = createDevice(2).bundle;
  await keys.setDevices([mine, friend]);
  const previous = (await keys.securityCode(2))!;
  await keys.confirmCode(2, previous);
  keys.stop();
  await keys.start('voice.example', 9987, 1);
  await keys.setDevices([mine, friend, second]);
  const roster = [mine, friend, second].map(b => ({ device: b.deviceId, user: b.userId, signingKey: b.ed25519 }));
  assert.equal(keys.trust(2), 'changed');
  await assert.rejects(keys.approveRoster(roster), { code: 'identity' });
  await assert.rejects(keys.confirmCode(2, previous), { code: 'identity' });
  await keys.confirmCode(2, (await keys.securityCode(2))!);
  assert.equal(keys.trust(2), 'verified');
  assert.equal((await keys.approveRoster(roster)).device, mine.deviceId);
  await keys.setDevices([mine, friend]);
  assert.equal(keys.trustsRoster(roster), false);
});

test('a prior archive open never substitutes for live comparison or sender authentication', async () => {
  const store = new E2eeStore(memoryBackend());
  const keys = new KeyManager(host().made, store);
  const mine = await keys.start('voice.example', 9987, 1);
  const sender = createDevice(2);
  await keys.setDevices([mine, sender.bundle]);
  const secret = newEpochSecret();
  await store.saveEpochSecret(accountKeyOf('voice.example:9987', 1), 'text', 'ch', 1, secret);
  const textKey = await deriveAesKey(secret, 'text', 'ch', 1);
  let digest: Uint8Array = new Uint8Array();
  const { sealed } = await sealMessage({
    channelId: 'ch', epoch: 1, authorUserId: 2, device: sender, body: 'hello', textKey,
    live: async body => {
      digest = await sha384(unb64(body));
      return { generation: 'current', mls: 'authenticated' };
    },
  });
  const open = () => keys.open('ch', 12, 2, sealed);
  assert.equal((await open()).status, 'ok');
  keys.liveMessage(sealed, new Uint8Array(48));
  assert.equal((await open()).status, 'failed');
  keys.liveMessage(sealed, digest);
  assert.equal((await open()).status, 'ok');
  assert.equal((await keys.open('ch', 12, 2, { ...sealed, ct: 'invalid' })).status, 'failed');
  await keys.setDevices([mine]);
  assert.equal((await open()).status, 'failed');
});
