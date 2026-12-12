import assert from 'node:assert/strict';
import { test } from 'node:test';
import { b64, fromUtf8, unb64, utf8 } from './codec.ts';
import { createDevice } from './device.ts';
import { deriveAesKey, newEpochSecret } from './keys.ts';
import { openMessage, sealMessage } from './message.ts';
import type { SealedAttachment } from './types.ts';

const author = createDevice(12);
const secret = newEpochSecret();
const textKey = await deriveAesKey(secret, 'text', 'ch_x', 4);
const attachment: SealedAttachment = {
  id: 'att_1', key: b64(new Uint8Array(32).fill(7)), iv: b64(new Uint8Array(12).fill(3)),
  name: 'clip.mp4', type: 'video/mp4', kind: 'video', size: 123,
};
const seal = (over: Partial<Parameters<typeof sealMessage>[0]> = {}) =>
  sealMessage({ channelId: 'ch_x', epoch: 4, authorUserId: 12, device: author, textKey, body: 'hello', attachments: [attachment], ...over });
const openIn = { channelId: 'ch_x', authorUserId: 12, textKey, senderBundle: author.bundle };

test('seal and open round trip with attachments and a valid signature', async () => {
  const { sealed, uid } = await seal({ sentAt: 1765500000000 });
  assert.equal(sealed.epoch, 4);
  assert.equal(sealed.device, author.bundle.deviceId);
  assert.equal(unb64(uid).length, 16);
  const m = await openMessage(sealed, openIn);
  assert.equal(m.body, 'hello');
  assert.equal(m.uid, uid);
  assert.equal(m.sentAt, 1765500000000);
  assert.deepEqual(m.attachments, [attachment]);
  assert.equal(m.signatureValid, true);
});

test('an edit can keep its uid', async () => {
  const first = await seal();
  const edit = await seal({ uid: first.uid, body: 'edited' });
  assert.equal(edit.uid, first.uid);
  assert.equal((await openMessage(edit.sealed, openIn)).body, 'edited');
});

test('AAD binds channel, epoch, author and device', async () => {
  const { sealed } = await seal();
  await assert.rejects(openMessage(sealed, { ...openIn, channelId: 'ch_y' }));
  await assert.rejects(openMessage(sealed, { ...openIn, authorUserId: 13 }));
  await assert.rejects(openMessage({ ...sealed, epoch: 5 }, openIn));
  await assert.rejects(openMessage({ ...sealed, device: createDevice(12).bundle.deviceId }, openIn));
  await assert.rejects(openMessage(sealed, { ...openIn, textKey: await deriveAesKey(secret, 'text', 'ch_x', 5) }));
  const ct = unb64(sealed.ct);
  ct[0] ^= 1;
  await assert.rejects(openMessage({ ...sealed, ct: b64(ct) }, openIn));
});

const aadFor = (epoch: number, device: string) => utf8('invid-e2ee-msg-v1\0' + 'ch_x' + '\0' + epoch + '\0' + '12' + '\0' + device);
async function reseal(sealed: { iv: string; ct: string; device: string }, from: CryptoKey, fromEpoch: number, to: CryptoKey, toEpoch: number, edit: (p: Record<string, unknown>) => void) {
  const raw = new Uint8Array(await crypto.subtle.decrypt({ name: 'AES-GCM', iv: unb64(sealed.iv), additionalData: aadFor(fromEpoch, sealed.device) }, from, unb64(sealed.ct)));
  const plain = JSON.parse(fromUtf8(raw));
  edit(plain);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ct = new Uint8Array(await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: aadFor(toEpoch, sealed.device) }, to, utf8(JSON.stringify(plain))));
  return { epoch: toEpoch, device: sealed.device, iv: b64(iv), ct: b64(ct) };
}

test('signature covers sentAt, epoch and the attachments', async () => {
  const { sealed } = await seal();
  const later = await reseal(sealed, textKey, 4, textKey, 4, (p) => { p.sentAt = (p.sentAt as number) + 1; });
  assert.equal((await openMessage(later, openIn)).signatureValid, false);
  const noAtt = await reseal(sealed, textKey, 4, textKey, 4, (p) => { p.attachments = []; });
  assert.equal((await openMessage(noAtt, openIn)).signatureValid, false);
  // Replayed verbatim into another epoch by a member holding both keys.
  const key5 = await deriveAesKey(secret, 'text', 'ch_x', 5);
  const moved = await reseal(sealed, textKey, 4, key5, 5, () => {});
  assert.equal((await openMessage(moved, { ...openIn, textKey: key5 })).signatureValid, false);
  // Control: an untouched re-seal keeps a valid signature.
  assert.equal((await openMessage(await reseal(sealed, textKey, 4, textKey, 4, () => {}), openIn)).signatureValid, true);
});

test('a member forging another device\'s message gets signatureValid false', async () => {
  // A member holding key(text) re-seals with a different body but cannot produce the author's signature.
  const { sealed } = await seal();
  const raw = new Uint8Array(await crypto.subtle.decrypt(
    { name: 'AES-GCM', iv: unb64(sealed.iv), additionalData: utf8('invid-e2ee-msg-v1\0ch_x\x004\x0012\0' + sealed.device) },
    textKey, unb64(sealed.ct),
  ));
  const plain = JSON.parse(fromUtf8(raw));
  plain.body = 'forged';
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ct = new Uint8Array(await crypto.subtle.encrypt(
    { name: 'AES-GCM', iv, additionalData: utf8('invid-e2ee-msg-v1\0ch_x\x004\x0012\0' + sealed.device) },
    textKey, utf8(JSON.stringify(plain)),
  ));
  const m = await openMessage({ ...sealed, iv: b64(iv), ct: b64(ct) }, openIn);
  assert.equal(m.body, 'forged');
  assert.equal(m.signatureValid, false);
});

test('signature is invalid without, or with the wrong, sender bundle', async () => {
  const { sealed } = await seal();
  assert.equal((await openMessage(sealed, { ...openIn, senderBundle: undefined })).signatureValid, false);
  assert.equal((await openMessage(sealed, { ...openIn, senderBundle: createDevice(12).bundle })).signatureValid, false);
});

test('refuses to seal as another user', async () => {
  await assert.rejects(seal({ authorUserId: 99 }));
});

// Plaintext v2: mentions sealed inside the signature (community.md section 4).

const mentions = { users: [7, 9], roles: ['mods'], everyone: false, here: true };

test('without mentions the plaintext stays v1 and opens as before', async () => {
  const { sealed } = await seal();
  const raw = new Uint8Array(await crypto.subtle.decrypt({ name: 'AES-GCM', iv: unb64(sealed.iv), additionalData: aadFor(4, sealed.device) }, textKey, unb64(sealed.ct)));
  const plain = JSON.parse(fromUtf8(raw));
  assert.equal(plain.v, 1);
  assert.equal('mentions' in plain, false);
  const m = await openMessage(sealed, openIn);
  assert.equal(m.v, 1);
  assert.equal(m.mentions, undefined);
  assert.equal(m.signatureValid, true);
});

test('a v1 message with a stray mentions field still verifies and reports no mentions', async () => {
  const { sealed } = await seal();
  const stray = await reseal(sealed, textKey, 4, textKey, 4, (p) => { p.mentions = mentions; });
  const m = await openMessage(stray, openIn);
  assert.equal(m.signatureValid, true);
  assert.equal(m.mentions, undefined);
});

test('mentions make a v2 plaintext that opens with them and a valid signature', async () => {
  const { sealed } = await seal({ mentions });
  const raw = new Uint8Array(await crypto.subtle.decrypt({ name: 'AES-GCM', iv: unb64(sealed.iv), additionalData: aadFor(4, sealed.device) }, textKey, unb64(sealed.ct)));
  const plain = JSON.parse(fromUtf8(raw));
  assert.equal(plain.v, 2);
  assert.deepEqual(Object.keys(plain.mentions), ['users', 'roles', 'everyone', 'here']);
  const m = await openMessage(sealed, openIn);
  assert.equal(m.v, 2);
  assert.deepEqual(m.mentions, mentions);
  assert.equal(m.body, 'hello');
  assert.equal(m.signatureValid, true);
});

test('empty mentions are still v2', async () => {
  const empty = { users: [], roles: [], everyone: false, here: false };
  const m = await openMessage((await seal({ mentions: empty })).sealed, openIn);
  assert.equal(m.v, 2);
  assert.deepEqual(m.mentions, empty);
  assert.equal(m.signatureValid, true);
});

test('tampered mentions give signatureValid false', async () => {
  const { sealed } = await seal({ mentions });
  const edits: ((p: Record<string, unknown>) => void)[] = [
    (p) => { (p.mentions as typeof mentions).users = [7, 9, 10]; },
    (p) => { (p.mentions as typeof mentions).roles = []; },
    (p) => { (p.mentions as typeof mentions).everyone = true; },
    (p) => { (p.mentions as typeof mentions).here = false; },
  ];
  for (const edit of edits) {
    const forged = await reseal(sealed, textKey, 4, textKey, 4, edit);
    const m = await openMessage(forged, openIn);
    assert.equal(m.signatureValid, false);
  }
});

test('stripping mentions to pass as v1 breaks the signature; v2 without mentions is malformed', async () => {
  const { sealed } = await seal({ mentions });
  const downgraded = await reseal(sealed, textKey, 4, textKey, 4, (p) => { p.v = 1; delete p.mentions; });
  assert.equal((await openMessage(downgraded, openIn)).signatureValid, false);
  const missing = await reseal(sealed, textKey, 4, textKey, 4, (p) => { delete p.mentions; });
  await assert.rejects(openMessage(missing, openIn));
  // Adding mentions to a v1 message and calling it v2 does not verify either.
  const v1 = (await seal()).sealed;
  const upgraded = await reseal(v1, textKey, 4, textKey, 4, (p) => { p.v = 2; p.mentions = mentions; });
  assert.equal((await openMessage(upgraded, openIn)).signatureValid, false);
});

test('malformed mentions are refused when sealing and opening', async () => {
  await assert.rejects(seal({ mentions: { users: ['7'], roles: [], everyone: false, here: false } as never }));
  await assert.rejects(seal({ mentions: { users: [], roles: [], everyone: 'yes', here: false } as never }));
  const { sealed } = await seal({ mentions });
  const bad = await reseal(sealed, textKey, 4, textKey, 4, (p) => { p.mentions = { users: [-1], roles: [], everyone: false, here: false }; });
  await assert.rejects(openMessage(bad, openIn));
});
