import assert from 'node:assert/strict';
import test from 'node:test';
import { DeviceSelection, type Resolved } from './deviceSelection.ts';

const tick = () => new Promise(resolve => setTimeout(resolve, 0));

function setup(found: () => Resolved) {
  const sent: Record<string, unknown>[] = [];
  const failures: boolean[] = [];
  let lookups = 0;
  const selection = new DeviceSelection(async () => {
    lookups++;
    return found();
  }, command => sent.push(command), input => {
    failures.push(input);
    // What the client does on a failure: mute, which configures again.
    selection.configure({ op: 'local.config', muted: true, deafened: false }, 'mic', '');
  });
  return { selection, sent, failures, lookups: () => lookups };
}

test('a missing microphone is reported once and muted, not looked up again on every change', async () => {
  const { selection, sent, failures, lookups } = setup(() => ({ input: null, output: '' }));
  selection.configure({ op: 'local.config', muted: false, deafened: false }, 'mic', '');
  await tick();
  await tick();
  assert.deepEqual(failures, [true]);
  assert.equal(lookups(), 1);
  selection.configure({ op: 'local.config', muted: false, deafened: false }, 'mic', '');
  await tick();
  assert.equal(lookups(), 1);
  assert.deepEqual(failures, [true]);
  assert.equal(sent.at(-1)?.muted, true);
  assert.equal(sent.at(-1)?.deafened, false);
});

test('a missing microphone is looked up again when devices change or another one is chosen', async () => {
  let present = false;
  const { selection, sent, failures, lookups } = setup(() => ({ input: present ? 'native-mic' : null, output: '' }));
  selection.configure({ op: 'local.config', muted: false, deafened: false }, 'mic', '');
  await tick();
  assert.equal(lookups(), 1);
  present = true;
  selection.devicesChanged();
  await tick();
  assert.equal(lookups(), 2);
  assert.deepEqual(failures, [true]);
  assert.equal(sent.at(-1)?.inputId, 'native-mic');
  // Nothing missing: a device change does not look up again.
  selection.devicesChanged();
  await tick();
  assert.equal(lookups(), 2);
  selection.configure({ op: 'local.config', muted: false, deafened: false }, 'other', '');
  await tick();
  assert.equal(lookups(), 3);
});

test('a lookup that ends after leaving is ignored', async () => {
  let finish!: (value: Resolved) => void;
  const sent: Record<string, unknown>[] = [];
  const selection = new DeviceSelection(() => new Promise(resolve => { finish = resolve; }), command => sent.push(command), () => assert.fail('no failure after leaving'));
  selection.configure({ op: 'local.config' }, 'mic', 'speaker');
  selection.reset();
  finish({ input: null, output: null });
  await tick();
  assert.equal(sent.length, 1);
});
