import assert from 'node:assert/strict';
import { test } from 'node:test';
import { b64, bytesEqual, unb64 } from './codec.ts';
import { createDevice } from './device.ts';
import { newEpochSecret } from './keys.ts';
import type { WrapContext } from './types.ts';
import { unwrapSecret, wrapSecret } from './wrap.ts';

const sender = createDevice(1);
const me = createDevice(2);
const ctx: WrapContext = { scope: 'text', channelId: 'ch_x', epoch: 4, senderDeviceId: sender.bundle.deviceId };

const flip = (s: string, i = 0) => {
  const b = unb64(s);
  b[i] ^= 1;
  return b64(b);
};

test('wrap round trip with contract sizes', async () => {
  const secret = newEpochSecret();
  const w = await wrapSecret(secret, me.bundle, ctx);
  assert.equal(w.device, me.bundle.deviceId);
  assert.equal(unb64(w.eph).length, 32);
  assert.equal(unb64(w.kem).length, 1088);
  assert.equal(unb64(w.iv).length, 12);
  assert.equal(unb64(w.ct).length, 48);
  assert.ok(bytesEqual(await unwrapSecret(w, me, ctx), secret));
});

test('wrong recipient cannot unwrap', async () => {
  const w = await wrapSecret(newEpochSecret(), me.bundle, ctx);
  const other = createDevice(2);
  await assert.rejects(unwrapSecret(w, other, ctx));
  // Even if the wrap is relabelled for the other device, its keys do not fit.
  await assert.rejects(unwrapSecret({ ...w, device: other.bundle.deviceId }, other, ctx));
});

test('tampered eph, kem, iv, ct or context fails', async () => {
  const w = await wrapSecret(newEpochSecret(), me.bundle, ctx);
  await assert.rejects(unwrapSecret({ ...w, eph: flip(w.eph) }, me, ctx));
  await assert.rejects(unwrapSecret({ ...w, kem: flip(w.kem, 500) }, me, ctx));
  await assert.rejects(unwrapSecret({ ...w, iv: flip(w.iv) }, me, ctx));
  await assert.rejects(unwrapSecret({ ...w, ct: flip(w.ct, 40) }, me, ctx));
  await assert.rejects(unwrapSecret(w, me, { ...ctx, epoch: 5 }));
  await assert.rejects(unwrapSecret(w, me, { ...ctx, channelId: 'ch_y' }));
  await assert.rejects(unwrapSecret(w, me, { ...ctx, scope: 'voice' }));
  await assert.rejects(unwrapSecret(w, me, { ...ctx, senderDeviceId: me.bundle.deviceId }));
});

test('rejects secrets that are not 32 bytes', async () => {
  await assert.rejects(wrapSecret(new Uint8Array(31), me.bundle, ctx));
});
