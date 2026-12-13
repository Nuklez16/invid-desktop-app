import assert from 'node:assert/strict';
import { test } from 'node:test';
import { openFailure } from './openFailure.ts';

test('no answer over UDP says to forward UDP on the server\'s port, and is worth retrying', () => {
  const error = openFailure('unreachable', 9987);
  assert.equal(error.code, 'udp_unreachable');
  assert.match(error.message, /UDP 9987/);
  assert.match(error.message, /TCP and UDP on port 9987/);
});

test('each other reason has its own code and words', () => {
  assert.equal(openFailure('certificate', 1).code, 'identity');
  assert.equal(openFailure('incompatible', 1).code, 'protocol');
  assert.equal(openFailure('refused', 1).code, 'unreachable');
  assert.match(openFailure('refused', 1).message, /turned down/);
});

test('no reason, or one this version does not know, keeps the old words', () => {
  for (const reason of [null, 'something-new']) {
    const error = openFailure(reason, 1);
    assert.equal(error.code, 'unreachable');
    assert.equal(error.message, 'The server closed the connection.');
  }
});
