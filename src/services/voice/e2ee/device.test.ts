import assert from 'node:assert/strict';
import { test } from 'node:test';
import { b64, unb64 } from './codec.ts';
import { createDevice, securityCode, signBundle, verifyBundle } from './device.ts';

test('bundle has contract sizes and a valid signature', () => {
  const { bundle, secrets } = createDevice(12);
  assert.equal(bundle.v, 1);
  assert.equal(bundle.userId, 12);
  assert.equal(unb64(bundle.deviceId).length, 16);
  assert.equal(unb64(bundle.x25519).length, 32);
  assert.equal(unb64(bundle.mlkem).length, 1184);
  assert.equal(unb64(bundle.ed25519).length, 32);
  assert.equal(unb64(bundle.sig).length, 64);
  assert.equal(secrets.mlkem.length, 2400);
  assert.ok(verifyBundle(bundle));
  assert.deepEqual(signBundle(bundle, secrets.ed25519), bundle);
});

test('userId 0 (the server history device) is a valid bundle; negative ids are not', () => {
  const h = createDevice(0);
  assert.ok(verifyBundle(h.bundle));
  assert.throws(() => createDevice(-1));
  assert.equal(verifyBundle(signBundle({ ...h.bundle, userId: -1 }, h.secrets.ed25519)), false);
});

test('tampered bundles fail verification', () => {
  const { bundle } = createDevice(12);
  assert.equal(verifyBundle({ ...bundle, userId: 13 }), false);
  assert.equal(verifyBundle({ ...bundle, createdAt: bundle.createdAt + 1 }), false);
  assert.equal(verifyBundle({ ...bundle, x25519: createDevice(12).bundle.x25519 }), false);
  const sig = unb64(bundle.sig);
  sig[0] ^= 1;
  assert.equal(verifyBundle({ ...bundle, sig: b64(sig) }), false);
  assert.equal(verifyBundle({ ...bundle, mlkem: bundle.mlkem.slice(0, -4) }), false);
  assert.equal(verifyBundle({ ...bundle, v: 2 }), false);
  assert.equal(verifyBundle(null), false);
  assert.equal(verifyBundle({ ...bundle, sig: bundle.sig + '=' }), false);
});

test('security code: 12 groups of 5 digits, stable and order independent', async () => {
  const a = createDevice(7).bundle;
  const b = createDevice(7).bundle;
  const code = await securityCode([a, b]);
  assert.match(code, /^\d{5}( \d{5}){11}$/);
  assert.equal(await securityCode([b, a]), code);
  assert.equal(await securityCode([a, b]), code);
  assert.notEqual(await securityCode([a]), code);
  // A re-signed bundle (new createdAt) with the same keys keeps the code.
  assert.equal(await securityCode([{ ...a, createdAt: 1 }, b]), code);
  await assert.rejects(securityCode([a, createDevice(8).bundle]));
});

test('security code digit extraction matches the contract (20-bit groups mod 100000)', async () => {
  // Recompute independently from the SHA-384 digest.
  const a = createDevice(1).bundle;
  const keys = [a.ed25519, a.x25519, a.mlkem].map((k) => unb64(k));
  const input = new Uint8Array(keys.reduce((n, k) => n + k.length, 0));
  let o = 0;
  for (const k of keys) { input.set(k, o); o += k.length; }
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-384', input)).subarray(0, 30);
  let big = 0n;
  for (const byte of digest) big = (big << 8n) | BigInt(byte);
  const expected = Array.from({ length: 12 }, (_, g) =>
    String(Number((big >> BigInt(240 - 20 * (g + 1))) & 0xfffffn) % 100000).padStart(5, '0'),
  ).join(' ');
  assert.equal(await securityCode([a]), expected);
});
