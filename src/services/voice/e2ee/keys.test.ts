import assert from 'node:assert/strict';
import { test } from 'node:test';
import { bytesEqual } from './codec.ts';
import { hkdf } from '@noble/hashes/hkdf.js';
import { sha384 } from '@noble/hashes/sha2.js';
import { deriveAesKey, deriveKey, newEpochSecret } from './keys.ts';
import { hkdf384 } from './primitives.ts';

test('derivation is deterministic and separated by purpose, channel and epoch', async () => {
  const s = newEpochSecret();
  const k = await deriveKey(s, 'text', 'ch_x', 4);
  assert.equal(k.length, 32);
  assert.ok(bytesEqual(k, await deriveKey(s, 'text', 'ch_x', 4)));
  const others = [
    await deriveKey(s, 'files', 'ch_x', 4),
    await deriveKey(s, 'voice', 'ch_x', 4),
    await deriveKey(s, 'text', 'ch_y', 4),
    await deriveKey(s, 'text', 'ch_x', 5),
    await deriveKey(newEpochSecret(), 'text', 'ch_x', 4),
  ];
  for (const o of others) assert.ok(!bytesEqual(k, o));
});

test('matches HKDF-SHA-384 with the contract info string', async () => {
  const s = newEpochSecret();
  const base = await crypto.subtle.importKey('raw', s, 'HKDF', false, ['deriveBits']);
  const info = new TextEncoder().encode('invid-e2ee-v1 voice\0ch_v\x007');
  const expected = new Uint8Array(await crypto.subtle.deriveBits({ name: 'HKDF', hash: 'SHA-384', salt: new Uint8Array(0), info }, base, 256));
  assert.ok(bytesEqual(await deriveKey(s, 'voice', 'ch_v', 7), expected));
});

test('AES key is non-extractable', async () => {
  const key = await deriveAesKey(newEpochSecret(), 'text', 'ch_x', 1);
  assert.equal(key.extractable, false);
  assert.equal(newEpochSecret().length, 32);
  await assert.rejects(deriveKey(new Uint8Array(16), 'text', 'c', 1));
  await assert.rejects(deriveKey(newEpochSecret(), 'text', 'c', 0));
});

test('HKDF matches an independent implementation, including info over 1024 bytes (wrap ctx)', async () => {
  for (const len of [0, 40, 1300]) {
    const ikm = crypto.getRandomValues(new Uint8Array(64));
    const info = crypto.getRandomValues(new Uint8Array(len));
    assert.ok(bytesEqual(await hkdf384(ikm, info), hkdf(sha384, ikm, new Uint8Array(0), info, 32)));
    assert.ok(bytesEqual(await hkdf384(ikm, info, 100), hkdf(sha384, ikm, undefined, info, 100)));
  }
});
