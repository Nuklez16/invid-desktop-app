import assert from 'node:assert/strict';
import { test } from 'node:test';
import { b64, unb64 } from './codec.ts';
import { createDevice } from './device.ts';
import { openPoke, POKE_TEXT_MAX, sealPoke } from './poke.ts';

const ana = createDevice(1);
const benDesk = createDevice(2);
const benLaptop = createDevice(2);
const cara = createDevice(3);

test('a poke opens on each of the recipient\'s devices, signed by the sender', async () => {
  const sealed = await sealPoke({ text: 'come to Gaming 🎮', device: ana, to: 2, recipients: [benDesk.bundle, benLaptop.bundle] });
  assert.equal(sealed.from, 1);
  assert.equal(sealed.to, 2);
  assert.equal(sealed.wraps.length, 2);
  for (const me of [benDesk, benLaptop]) {
    const opened = await openPoke(sealed, { me, senderBundle: ana.bundle });
    assert.equal(opened.text, 'come to Gaming 🎮');
    assert.equal(opened.sentAt, sealed.sentAt);
  }
});

test('only the recipient\'s own devices are wrapped for, and nobody else can open it', async () => {
  const sealed = await sealPoke({ text: 'hi', device: ana, to: 2, recipients: [benDesk.bundle, cara.bundle] });
  assert.deepEqual(sealed.wraps.map((wrap) => wrap.device), [benDesk.bundle.deviceId]);
  await assert.rejects(openPoke(sealed, { me: cara, senderBundle: ana.bundle }));
  await assert.rejects(openPoke(sealed, { me: benLaptop, senderBundle: ana.bundle }), /not sealed for this device/);
  await assert.rejects(sealPoke({ text: 'hi', device: ana, to: 2, recipients: [cara.bundle] }), /no devices/);
});

test('a changed outside, ciphertext or sender is refused', async () => {
  const sealed = await sealPoke({ text: 'hi', device: ana, to: 2, recipients: [benDesk.bundle] });
  const open = (changed: object, senderBundle = ana.bundle) => openPoke({ ...sealed, ...changed }, { me: benDesk, senderBundle });
  // The server can't pass it off as from someone else, or as sent at another time.
  await assert.rejects(open({ from: 3 }, cara.bundle));
  await assert.rejects(open({ sentAt: sealed.sentAt + 1 }));
  const ct = unb64(sealed.ct);
  ct[0] ^= 1;
  await assert.rejects(open({ ct: b64(ct) }));
  // Without the sender's pinned device, or with another of theirs, it is not shown.
  await assert.rejects(openPoke(sealed, { me: benDesk, senderBundle: undefined }), /unknown sender/);
  await assert.rejects(open({}, createDevice(1).bundle), /unknown sender/);
});

test('a forged signature from someone who holds the secret is refused', async () => {
  // Cara seals a note claiming to be Ana, using her own key: the outside says Ana's device, so Ana's bundle checks the signature.
  const forged = await sealPoke({ text: 'from ana, honest', device: { ...cara, bundle: { ...cara.bundle, userId: 1, deviceId: ana.bundle.deviceId } }, to: 2, recipients: [benDesk.bundle] });
  await assert.rejects(openPoke(forged, { me: benDesk, senderBundle: ana.bundle }), /bad poke signature/);
});

test('a note is 1 to 100 characters', async () => {
  await assert.rejects(sealPoke({ text: '  ', device: ana, to: 2, recipients: [benDesk.bundle] }));
  await assert.rejects(sealPoke({ text: 'x'.repeat(POKE_TEXT_MAX + 1), device: ana, to: 2, recipients: [benDesk.bundle] }));
  const full = await sealPoke({ text: '🙂'.repeat(POKE_TEXT_MAX), device: ana, to: 2, recipients: [benDesk.bundle] });
  assert.equal((await openPoke(full, { me: benDesk, senderBundle: ana.bundle })).text, '🙂'.repeat(POKE_TEXT_MAX));
});
