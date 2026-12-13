import assert from 'node:assert/strict';
import test from 'node:test';
import { NativeText } from './nativeText.ts';
import type { KeyManager } from './keys.ts';
import type { NativeConnection } from './nativeConnection.ts';

test('only authenticated live bodies and exact local echoes reach message handling', async () => {
  let reads = 0;
  const link = {
    async text(command: { op: string }) {
      if (command.op === 'open') {
        reads++;
        return { body: 'YQ' };
      }
      return { mls: 'outbound' };
    },
  } as unknown as NativeConnection;
  const keys = {
    approveRoster: async () => ({ device: 'mine' }),
    trustsRoster: () => true,
    liveMessage: () => {},
  } as unknown as KeyManager;
  const context = { channelId: 'channel', generation: 'current' };
  const text = new NativeText(link, 'server', keys, async () => context);
  const send = (event: string, data = {}) => new Promise<boolean>(resolve => {
    text.handle({ event, ...context, ...data }, () => resolve(true), () => resolve(false));
  });
  const message = { channelId: context.channelId, body: '', deleted: false };
  const sealed = { v: 2, generation: context.generation, epoch: 1, mls: 'incoming', device: 'other' };
  const unexpected = () => assert.fail('group negotiation failed');
  for (const event of ['text.roster', 'text.ready']) text.handle({ ...context, event }, unexpected, unexpected);
  for (const bad of [null, { ...sealed, v: 1 }, { ...sealed, generation: 'previous' }, { ...sealed, device: 'mine' }]) {
    assert.equal(await send('message', { message: { ...message, sealed: bad } }), false);
    assert.equal(await send('message.updated', { edited: true, message: { ...message, sealed: bad } }), false);
  }
  assert.equal(reads, 0);
  assert.equal(await send('message', { message: { ...message, sealed } }), true);
  const packet = await text.seal(context.channelId, 1, 'YQ');
  const echo = { message: { ...message, sealed: { ...sealed, ...packet, device: 'mine' } } };
  assert.equal(await send('message', echo), true);
  assert.equal(await send('message', echo), false);
  assert.equal(reads, 1);
  text.close();
});

test("a reader's bad key package is rejected by name: no welcome, no confirm, no failure notice", async () => {
  const link = {
    async text(command: { op: string }) {
      if (command.op === 'packages') return { rejected: 'their-device' };
      return {};
    },
  } as unknown as NativeConnection;
  const keys = { approveRoster: async () => ({ device: 'mine' }), trustsRoster: () => true } as unknown as KeyManager;
  const requests: { op: string; data: Record<string, unknown> }[] = [];
  const text = new NativeText(link, 'server', keys, async (op, data) => {
    requests.push({ op, data });
    return {};
  });
  const context = { channelId: 'channel', generation: 'g1' };
  let failed = 0;
  await new Promise<void>((resolve) => {
    text.handle({ event: 'text.packages', ...context, packages: ['bad'] }, () => {}, () => failed++);
    // The chain settles after the request; a later event on the channel runs after it.
    text.handle({ event: 'other', ...context }, resolve, resolve);
  });
  assert.equal(failed, 0);
  assert.deepEqual(requests, [{ op: 'text.reject', data: { ...context, device: 'their-device' } }]);
  text.close();
});
