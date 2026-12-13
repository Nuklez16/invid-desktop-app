import assert from 'node:assert/strict';
import { test } from 'node:test';
import { cleanVoicePrefs, DEFAULT_VOICE_PREFS } from './prefs.ts';

test('stored settings of the wrong type fall back to their defaults', () => {
  const prefs = cleanVoicePrefs({
    hotkeys: [null, { action: 'ptt', keys: 'F13' }, { action: 'toggle_mute' }],
    outputVolume: 'loud',
    userVolume: { 2: 'x', 3: 1.5, 4: 9 },
    logHidden: 'people',
    soundsOff: ['message', 4],
    mutedUsers: [2, '3'],
    transmit: 'shout',
    rememberMute: 'yes',
    sensitivity: -30,
  });
  assert.deepEqual(prefs.hotkeys, [{ action: 'ptt', keys: 'F13' }]);
  assert.equal(prefs.outputVolume, DEFAULT_VOICE_PREFS.outputVolume);
  assert.deepEqual(prefs.userVolume, { 3: 1.5, 4: 2 });
  assert.deepEqual(prefs.logHidden, []);
  assert.deepEqual(prefs.soundsOff, ['message']);
  assert.deepEqual(prefs.mutedUsers, [2]);
  assert.equal(prefs.transmit, 'voice');
  assert.equal(prefs.rememberMute, true);
  assert.equal(prefs.sensitivity, -30);
});

test('nothing stored is the defaults; the old sounds switch is the "No sounds" pack', () => {
  assert.deepEqual(cleanVoicePrefs(null), DEFAULT_VOICE_PREFS);
  assert.equal(cleanVoicePrefs({ soundsEnabled: false }).soundPack, 'off');
  assert.equal('soundsEnabled' in cleanVoicePrefs({ soundsEnabled: false }), false);
});

test('screen share choices are kept only when they are ones the popover offers', () => {
  assert.deepEqual(
    [cleanVoicePrefs({ shareHeight: 720, shareFps: 60, shareAudio: false })].map(({ shareHeight, shareFps, shareAudio }) => [shareHeight, shareFps, shareAudio]),
    [[720, 60, false]],
  );
  const odd = cleanVoicePrefs({ shareHeight: 1440, shareFps: 24, shareAudio: 'yes' });
  assert.equal(odd.shareHeight, 1080);
  assert.equal(odd.shareFps, 30);
  assert.equal(odd.shareAudio, true);
});
