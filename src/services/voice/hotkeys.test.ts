import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keysOf, keysLabel } from './hotkeys.ts';

test('lock keys capture independently of lock state and have readable labels', () => {
  for (const [code, label] of [['CapsLock', 'Caps Lock'], ['ScrollLock', 'Scroll Lock'], ['NumLock', 'Num Lock']]) {
    for (const locked of [false, true]) {
      const event = { code, getModifierState: () => locked } as unknown as KeyboardEvent;
      assert.equal(keysOf(event), code);
      assert.equal(keysOf({ ...event, ctrlKey: true, shiftKey: true }), `Control+Shift+${code}`);
    }
    assert.equal(keysLabel(code), label);
    assert.equal(keysLabel(`Control+${code}`), `Ctrl + ${label}`);
  }
});
