import assert from 'node:assert/strict';
import { test } from 'node:test';
import { blobType, looksLike } from './fileTypes.ts';

test('a decrypted blob gets its type only when it matches a known kind', () => {
  assert.equal(blobType({ kind: 'image', type: 'image/png' }), 'image/png');
  assert.equal(blobType({ kind: 'audio', type: 'audio/ogg' }), 'audio/ogg');
  assert.equal(blobType({ kind: 'image', type: 'text/html' }), 'application/octet-stream');
  // `kind` from an old plain message is not trusted to be a pattern.
  assert.equal(blobType({ kind: 'image|text' as 'image', type: 'text/html' }), 'application/octet-stream');
  assert.equal(blobType({ kind: 'text' as 'image', type: 'text/html' }), 'application/octet-stream');
  assert.equal(blobType({ kind: 'video', type: 'video/mp4; codecs=x' }), 'application/octet-stream');
});

test('file contents are checked against their type', () => {
  assert.equal(looksLike('image/png', new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0])), true);
  assert.equal(looksLike('image/png', new Uint8Array([0xff, 0xd8, 0xff])), false);
  assert.equal(looksLike('image/jpeg', new Uint8Array([0xff, 0xd8, 0xff, 0xe0])), true);
  assert.equal(looksLike('text/html', new TextEncoder().encode('<html>')), false);
});
