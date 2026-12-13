import assert from 'node:assert/strict';
import { test } from 'node:test';
import { describeUpload, TAG_BYTES, uploadRefusal } from './uploadFailure.ts';

const limit = { enabled: true, maxBytes: 25 * 1048576 };

test('a file is too large when its encrypted size passes the limit, and that is checked before empty', () => {
  assert.equal(uploadRefusal(limit.maxBytes - TAG_BYTES, limit), null);
  assert.equal(uploadRefusal(limit.maxBytes - TAG_BYTES + 1, limit), 'too_large');
  assert.equal(uploadRefusal(0, limit), 'empty');
  assert.equal(uploadRefusal(0, { enabled: true, maxBytes: 0 }), 'too_large');
});

test('failures read as a reason, a detail and the size', () => {
  assert.deepEqual(describeUpload('too_large', 'x', '30 MB', limit), { line: 'Too large · the limit is 25 MB · 30 MB', retry: false });
  assert.deepEqual(describeUpload('empty', 'x', '0 B', limit), { line: 'Empty file · nothing to upload · 0 B', retry: false });
  assert.deepEqual(describeUpload('unreachable', 'x', '5 MB', limit), { line: 'Upload failed · connection lost · 5 MB', retry: true });
  assert.equal(describeUpload('disconnected', 'x', '5 MB', limit)?.retry, true);
});

test('other refusals show the server\'s words and no retry; a cancel is not a failure', () => {
  assert.deepEqual(describeUpload('full', 'The server\'s storage is full.', '5 MB', limit), { line: 'Upload failed · The server\'s storage is full.', retry: false });
  assert.equal(describeUpload('cancelled', 'Upload cancelled.', '5 MB', limit), null);
});
