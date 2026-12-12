import assert from 'node:assert/strict';
import { test } from 'node:test';
import { b64, bytesEqual, fromUtf8, unb64, utf8 } from './codec.ts';
import { createDevice } from './device.ts';
import { decryptFile, encryptFile, openFileMeta, sealFileMeta } from './files.ts';
import { deriveAesKey, newEpochSecret } from './keys.ts';

test('file encrypt/decrypt round trip with a fresh key each time', async () => {
  const data = new Uint8Array(200_000).map((_, i) => (i * 31) & 0xff);
  const a = await encryptFile(data);
  const b = await encryptFile(data);
  assert.equal(a.key.length, 32);
  assert.equal(a.iv.length, 12);
  assert.equal(a.ciphertext.length, data.length + 16);
  assert.ok(!bytesEqual(a.key, b.key));
  assert.ok(bytesEqual(await decryptFile(a.ciphertext, a.key, a.iv), data));
  assert.ok(bytesEqual(await decryptFile(a.ciphertext, b64(a.key), b64(a.iv)), data));
});

test('tampered file or wrong key fails', async () => {
  const a = await encryptFile(new Uint8Array([1, 2, 3, 4]));
  const ct = a.ciphertext.slice();
  ct[1] ^= 1;
  await assert.rejects(decryptFile(ct, a.key, a.iv));
  await assert.rejects(decryptFile(a.ciphertext, (await encryptFile(new Uint8Array(1))).key, a.iv));
});

test('file record seal/open is bound to channel, epoch and device', async () => {
  const device = createDevice(3);
  const secret = newEpochSecret();
  const filesKey = await deriveAesKey(secret, 'files', 'ch_x', 2);
  const enc = await encryptFile(new Uint8Array([9]));
  const record = { name: 'notes.pdf', type: 'application/pdf', key: b64(enc.key), iv: b64(enc.iv) };
  const meta = await sealFileMeta({ channelId: 'ch_x', epoch: 2, device, filesKey, record });
  assert.equal(meta.device, device.bundle.deviceId);
  const opened = await openFileMeta(meta, { channelId: 'ch_x', filesKey, senderBundle: device.bundle });
  assert.deepEqual(opened, { ...record, signatureValid: true, epoch: 2, device: device.bundle.deviceId });
  assert.equal((await openFileMeta(meta, { channelId: 'ch_x', filesKey })).signatureValid, false);
  assert.equal((await openFileMeta(meta, { channelId: 'ch_x', filesKey, senderBundle: createDevice(3).bundle })).signatureValid, false);
  await assert.rejects(openFileMeta(meta, { channelId: 'ch_y', filesKey }));
  await assert.rejects(openFileMeta({ ...meta, epoch: 3 }, { channelId: 'ch_x', filesKey }));
  await assert.rejects(openFileMeta({ ...meta, device: createDevice(3).bundle.deviceId }, { channelId: 'ch_x', filesKey }));
  // The text key of the same epoch cannot open file records.
  await assert.rejects(openFileMeta(meta, { channelId: 'ch_x', filesKey: await deriveAesKey(secret, 'text', 'ch_x', 2) }));
  const ct = unb64(meta.ct);
  ct[0] ^= 1;
  await assert.rejects(openFileMeta({ ...meta, ct: b64(ct) }, { channelId: 'ch_x', filesKey }));
});

test('a member forging a file record gets signatureValid false', async () => {
  const device = createDevice(3);
  const filesKey = await deriveAesKey(newEpochSecret(), 'files', 'ch_x', 2);
  const record = { name: 'a.txt', type: 'text/plain', key: b64(new Uint8Array(32)), iv: b64(new Uint8Array(12)) };
  const meta = await sealFileMeta({ channelId: 'ch_x', epoch: 2, device, filesKey, record });
  const aad = utf8('invid-e2ee-file-v1\0' + 'ch_x' + '\0' + '2' + '\0' + meta.device);
  const plain = JSON.parse(fromUtf8(new Uint8Array(await crypto.subtle.decrypt({ name: 'AES-GCM', iv: unb64(meta.iv), additionalData: aad }, filesKey, unb64(meta.ct)))));
  assert.equal(typeof plain.sig, 'string');
  plain.name = 'evil.exe';
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ct = new Uint8Array(await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: aad }, filesKey, utf8(JSON.stringify(plain))));
  const opened = await openFileMeta({ ...meta, iv: b64(iv), ct: b64(ct) }, { channelId: 'ch_x', filesKey, senderBundle: device.bundle });
  assert.equal(opened.name, 'evil.exe');
  assert.equal(opened.signatureValid, false);
});
