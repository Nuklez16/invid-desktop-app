import assert from 'node:assert/strict';
import { test } from 'node:test';
import { b64, bytesEqual, unb64 } from './codec.ts';
import { commitPairs, createCommit, createShare, openCommit, pairsFor, verifyCommit } from './commit.ts';
import { createDevice } from './device.ts';
import { newEpochSecret } from './keys.ts';

const sender = createDevice(1);
const alice = createDevice(2);
const bob = createDevice(3);
const base = { scope: 'text' as const, channelId: 'ch_x', epoch: 4 };

test('commit signs, verifies and opens for every recipient', async () => {
  const secret = newEpochSecret();
  const c = await createCommit({ ...base, secret, sender, recipients: [bob.bundle, alice.bundle, sender.bundle, alice.bundle] });
  assert.equal(c.wraps.length, 3);
  assert.deepEqual(c.wraps.map((w) => w.device), [...c.wraps.map((w) => w.device)].sort());
  assert.equal(c.sender, sender.bundle.deviceId);
  assert.deepEqual(c.pairs, await pairsFor(c.wraps));
  assert.deepEqual(c.pairs.map((p) => p[0]), c.wraps.map((w) => w.device));
  assert.deepEqual(Object.keys(c), ['scope', 'channelId', 'epoch', 'sender', 'createdAt', 'pairs', 'wraps', 'sig']);
  assert.ok(await verifyCommit(c, sender.bundle));
  for (const d of [sender, alice, bob]) assert.ok(bytesEqual(await openCommit(c, d), secret));
  await assert.rejects(openCommit(c, createDevice(4)));
});

test('signature tamper and wrong sender fail', async () => {
  const c = await createCommit({ ...base, secret: newEpochSecret(), sender, recipients: [alice.bundle] });
  const sig = unb64(c.sig);
  sig[5] ^= 1;
  assert.equal(await verifyCommit({ ...c, sig: b64(sig) }, sender.bundle), false);
  assert.equal(await verifyCommit(c, alice.bundle), false);
  assert.equal(await verifyCommit({ ...c, epoch: 5 }, sender.bundle), false);
  assert.equal(await verifyCommit({ ...c, channelId: 'ch_y' }, sender.bundle), false);
  assert.equal(await verifyCommit({ ...c, scope: 'voice' }, sender.bundle), false);
  assert.equal(await verifyCommit({ ...c, createdAt: c.createdAt + 1 }, sender.bundle), false);
});

test('signature binds the hash of every wrap', async () => {
  const secret = newEpochSecret();
  const { pairs: _drop, ...c } = await createCommit({ ...base, secret, sender, recipients: [alice.bundle, bob.bundle] });
  const full = { ...c, pairs: _drop };
  assert.ok(await verifyCommit(full, sender.bundle));
  // With pairs present, a swapped wrap no longer matches its signed hash.
  const swapped = await createCommit({ ...base, secret: newEpochSecret(), sender: bob, recipients: [alice.bundle] });
  assert.equal(await verifyCommit({ ...full, wraps: full.wraps.map((w) => (w.device === alice.bundle.deviceId ? swapped.wraps[0] : w)) }, sender.bundle), false);
  // Tampered pairs break the signature.
  const badPairs = full.pairs.map(([d, h], i): [string, string] => [d, i === 0 ? h.replace(/^./, (ch) => (ch === 'A' ? 'B' : 'A')) : h]);
  assert.equal(await verifyCommit({ ...full, pairs: badPairs }, sender.bundle), false);
  // Without pairs (tolerated legacy shape), the hashes are recomputed from the wraps:
  // Swapping in a server-made wrap for alice (another secret) breaks the signature.
  const forged = await createCommit({ ...base, secret: newEpochSecret(), sender: bob, recipients: [alice.bundle] });
  const wraps = c.wraps.map((w) => (w.device === alice.bundle.deviceId ? forged.wraps[0] : w));
  // (the Commit type requires pairs, so the legacy shape is cast)
  const legacy = (wraps: typeof c.wraps) => ({ ...c, wraps }) as unknown as typeof full;
  assert.ok(await verifyCommit(legacy(c.wraps), sender.bundle));
  assert.equal(await verifyCommit(legacy(wraps), sender.bundle), false);
  // Dropping or adding a wrap breaks it too.
  assert.equal(await verifyCommit(legacy(c.wraps.slice(1)), sender.bundle), false);
  assert.equal(await verifyCommit(legacy([...c.wraps, forged.wraps[0]]), sender.bundle), false);
  assert.equal(await verifyCommit({ ...full, wraps: [...full.wraps, forged.wraps[0]] }, sender.bundle), false);
});

test('a commit trimmed to one wrap verifies with the signed pairs attached', async () => {
  const c = await createCommit({ ...base, secret: newEpochSecret(), sender, recipients: [alice.bundle, bob.bundle] });
  const pairs = await commitPairs(c.wraps);
  const mine = c.wraps.filter((w) => w.device === bob.bundle.deviceId);
  const { pairs: _p, ...noPairs } = c;
  assert.equal(await verifyCommit({ ...noPairs, wraps: mine } as unknown as typeof c, sender.bundle), false);
  assert.ok(await verifyCommit({ ...c, wraps: mine }, sender.bundle));
  assert.ok(bytesEqual(await openCommit({ ...c, wraps: mine }, bob), await openCommit(c, bob)));
  // A wrap that does not match its signed hash is rejected.
  const other = await createCommit({ ...base, secret: newEpochSecret(), sender, recipients: [bob.bundle] });
  assert.equal(await verifyCommit({ ...c, wraps: other.wraps, pairs }, sender.bundle), false);
  // Unsorted pairs are rejected.
  assert.equal(await verifyCommit({ ...c, wraps: mine, pairs: [...pairs].reverse() }, sender.bundle), false);
});

test('a share is a one-wrap commit of an existing epoch', async () => {
  const secret = newEpochSecret();
  const s = await createShare({ ...base, secret, sender: alice, recipient: bob.bundle });
  assert.equal(s.wraps.length, 1);
  assert.ok(await verifyCommit(s, alice.bundle));
  assert.ok(bytesEqual(await openCommit(s, bob), secret));
});
