import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Activation, type ActivationConfig } from './activation.ts';
import { cleanVoicePrefs } from './prefs.ts';

const config: ActivationConfig = {
  transmit: 'voice', sensitivity: -45, voiceReleaseMs: 500, pttReleaseMs: 200, allowed: true, held: false,
};

function render(gate: Activation, level: number, length: number) {
  const output = new Float32Array(length);
  gate.process(new Float32Array(length).fill(level), output);
  return output;
}

test('a new or unauthorised microphone is silent, including during release', () => {
  const gate = new Activation(48000);
  assert.ok(render(gate, 1, 1000).every(x => x === 0));
  gate.configure(config);
  assert.ok(render(gate, .02, 256).some(x => x > 0));
  gate.configure({ ...config, allowed: false });
  assert.equal(gate.speaking, false);
  assert.ok(render(gate, 1, 256).every(x => x === 0));
  gate.configure({ ...config, sensitivity: -70 });
  assert.ok(render(gate, 0, 12000).every(x => x === 0));
  assert.equal(gate.open, false);
});

for (const rate of [44100, 48000, 96000]) {
  test('onset, ramps and independent holds at ' + rate + ' Hz', () => {
    const gate = new Activation(rate);
    gate.configure({ ...config, voiceReleaseMs: 225 });
    const burst = render(gate, .08, Math.round(.003 * rate));
    assert.ok(burst.findIndex(x => x > 0) < .001 * rate);
    assert.ok(burst.at(-1)! > .079);
    assert.ok(gate.speaking);
    render(gate, .0001, Math.round(.16 * rate));
    assert.ok(!gate.speaking && gate.open);
    // The rest of the hold, then a 70 ms fade.
    const closing = render(gate, .0001, Math.round(.16 * rate));
    assert.ok(closing.some(x => x > 0 && x < .00009));
    assert.equal(closing.at(-1), 0);
    assert.equal(gate.open, false);
  });
}

test('hysteresis sustains quiet syllables, and live sensitivity changes apply', () => {
  const gate = new Activation(48000);
  gate.configure({ ...config, sensitivity: -40 });
  render(gate, .008, 500);
  assert.ok(!gate.open);
  render(gate, .012, 500);
  render(gate, .008, 24000);
  assert.ok(gate.speaking);
  gate.configure({ ...config, sensitivity: 0, voiceReleaseMs: 50 });
  render(gate, .008, 3000);
  assert.ok(!gate.open);
});

test('push to talk uses only its own release and cannot reuse a revoked hold', () => {
  const gate = new Activation(48000);
  const ptt = { ...config, transmit: 'ptt' as const, pttReleaseMs: 50 };
  gate.configure(ptt);
  assert.ok(render(gate, 1, 80).every(x => !x));
  gate.configure({ ...ptt, held: true });
  render(gate, 0, 317);
  assert.ok(gate.open && !gate.speaking);
  gate.configure(ptt);
  assert.ok(render(gate, 1, 2400).every(x => x === 1));
  assert.ok(render(gate, 1, 93).every(x => !x));
  assert.ok(!gate.speaking);
  gate.configure({ ...ptt, held: true });
  render(gate, 1, 90);
  gate.configure({ ...ptt, allowed: false });
  gate.configure(ptt);
  assert.ok(render(gate, 1, 90).every(x => !x));
});

test('continuous audio is independent of actual speaking', () => {
  const gate = new Activation(48000);
  gate.configure({ ...config, transmit: 'continuous' });
  render(gate, .001, 511);
  assert.ok(gate.open && !gate.speaking);
  render(gate, .05, 129);
  assert.ok(gate.speaking);
  render(gate, 0, 8000);
  assert.ok(gate.open && !gate.speaking);
});

test('legacy settings preserve existing values and validate release independently', () => {
  const old = cleanVoicePrefs({ sensitivity: -52, pttReleaseMs: 750 });
  assert.equal(old.sensitivity, -52);
  assert.equal(old.pttReleaseMs, 750);
  assert.equal(old.voiceReleaseMs, 500);
  for (const [value, expected] of [[0, 50], [999, 999], [4000, 1500], [NaN, 500]]) {
    assert.equal(cleanVoicePrefs({ voiceReleaseMs: value }).voiceReleaseMs, expected);
  }
});

test('the old 225 ms default moves to 500 ms once; a value chosen since is kept', () => {
  assert.equal(cleanVoicePrefs({ voiceReleaseMs: 225 }).voiceReleaseMs, 500);
  assert.equal(cleanVoicePrefs({ voiceReleaseMs: 300 }).voiceReleaseMs, 300);
  const since = cleanVoicePrefs({ voiceReleaseMs: 225, voiceReleaseVersion: 2 });
  assert.equal(since.voiceReleaseMs, 225);
  assert.equal(cleanVoicePrefs(since).voiceReleaseMs, 225);
});

test('the gate fades out over about 70 ms after the hold', () => {
  const gate = new Activation(48000);
  gate.configure({ ...config, transmit: 'voice', sensitivity: -60, voiceReleaseMs: 50 });
  const out = new Float32Array(48000 * 0.4);
  const input = new Float32Array(out.length);
  input.fill(0.1, 0, 4800);
  input.fill(0.0001, 4800);
  gate.process(input, out);
  // Hold ends 50 ms (plus the 256-sample window) after the loud part.
  const closed = 4800 + 2400 + 256;
  const at = (ms: number) => out[closed + ms * 48] / 0.0001;
  assert.ok(at(30) > 0.4 && at(30) < 0.7, `30 ms into the fade: ${at(30)}`);
  assert.ok(at(75) === 0, `75 ms: ${at(75)}`);
});

test('remote metering has no output, follows variable block sizes and releases after speech', () => {
  const gate = new Activation(48000);
  gate.configure({ ...config, transmit: 'continuous' });
  for (const length of [16, 127, 256, 511]) gate.process(new Float32Array(length).fill(.03));
  assert.equal(gate.speaking, true);
  gate.process(new Float32Array(7100));
  assert.equal(gate.speaking, true);
  gate.process(new Float32Array(400));
  assert.equal(gate.speaking, false);
});

test('quiet background and a short consonant across rendering boundaries', () => {
  const gate = new Activation(48000);
  gate.configure(config);
  const samples = Float32Array.from({ length: 48000 }, (_, i) =>
    .002 * Math.sin(2 * Math.PI * 110 * i / 48000) + .001 * Math.sin(2 * Math.PI * 310 * i / 48000));
  gate.process(samples, new Float32Array(samples.length));
  assert.equal(gate.speaking, false);
  const consonant = Float32Array.from({ length: 240 }, (_, i) => .025 * Math.sin(i * 1.9));
  const output = new Float32Array(240);
  gate.process(consonant.subarray(0, 20), output.subarray(0, 20));
  gate.process(consonant.subarray(20), output.subarray(20));
  assert.ok(output.findIndex(value => value !== 0) < 48);
  assert.ok(gate.speaking);
  gate.configure({ ...config, allowed: false });
  gate.process(consonant, output);
  assert.ok(output.every(value => value === 0));
});
