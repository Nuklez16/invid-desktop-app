import assert from 'node:assert/strict';
import { test } from 'node:test';
import { archiveRecords } from './handoff.ts';
import { E2eeStore, memoryBackend } from './store.ts';
import { b64, unb64, fromUtf8 } from './codec.ts';
import { newEpochSecret } from './keys.ts';

test('empty handoff never generates a wrap key', async () => {
  const db = memoryBackend();
  assert.deepEqual(await archiveRecords(db), []);
  assert.equal(await db.get('meta', 'wrap-key'), undefined);
});

test('handoff preserves account slots and ciphertext, never exports the browser key', async () => {
  const db = memoryBackend();
  const store = new E2eeStore(db);
  const secret = newEpochSecret();
  await store.saveEpochSecret('voice:9987\0user', 'text', 'room', 2, secret);
  const [slot] = await db.keys('epochs', '');
  const original = structuredClone(await db.get('epochs', slot));
  const rows = await archiveRecords(db);
  assert.equal(rows.length, 1);
  assert.equal(rows[0].slot, slot);
  assert.equal(JSON.parse(fromUtf8(unb64(rows[0].data))), b64(secret));
  assert.deepEqual(rows, await archiveRecords(db));
  assert.deepEqual(await db.get('epochs', slot), original);
  await db.put('epochs', 'wrong-slot', original);
  await assert.rejects(archiveRecords(db));
  await db.delete('epochs', 'wrong-slot');
  await db.delete('meta', 'wrap-key');
  await assert.rejects(archiveRecords(db));
  assert.equal(await db.get('meta', 'wrap-key'), undefined);
});
