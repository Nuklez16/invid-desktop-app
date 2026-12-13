import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  buildReport, clearDiagnostics, DIAGNOSTIC_EVENTS_MAX, diagnosticEvents, recordDiagnostic, redactText, type DiagnosticsInput,
} from './diagnostics.ts';

const ticket = 'a3f9c2e81b7d4f60a3f9c2e81b7d4f60a3f9c2e81b7d4f60a3f9c2e81b7d4f60';
const token = 'q8ZtR2vKp0LmN7xYw3Bc9DfGh5Jk1SaUe4Ti6Oy8Pz0';
const pass = 'eyJhbGciOiJFZERTQSJ9.eyJzdWIiOjEyLCJzZXJ2ZXIiOiJ4In0.c2lnbmF0dXJlLWJ5dGVzLWhlcmU';
const securityCode = '48213 90457 11382 67290 55031 82746';
const key = 'MCowBQYDK2VwAyEA7kQ1nV9xZr3pT8wLm2Yc5Hb0Ue6Ji4Ok7Sa1Df9Gh2';

function input(overrides: Partial<DiagnosticsInput> = {}): DiagnosticsInput {
  return {
    appVersion: '0.6.1',
    os: 'Windows NT 10.0',
    server: { host: 'voice.example.com', port: 7000, protocol: 2, features: ['categories', 'member.leave'] },
    connection: { phase: 'connected', media: 'on', native: 'open' },
    media: { rttMs: 34, jitterTargetMs: 40, concealmentRequests: 3, maxAudioTickUs: 812, bogus: Number.NaN },
    devices: { input: 'Microphone (USB Audio)', output: '' },
    events: [
      { at: 1_700_000_000_000, kind: 'toast', text: `Couldn't send: ticket=${ticket}` },
      { at: 1_700_000_000_100, kind: 'error', text: `Ben Carter is not connected (token ${token})` },
      { at: 1_700_000_000_200, kind: 'error', text: `Pass rejected: ${pass}` },
      { at: 1_700_000_000_300, kind: 'toast', text: `Security code for ana: ${securityCode}` },
      { at: 1_700_000_000_400, kind: 'toast', text: 'Upload failed: tuesday demo notes.pdf is too large' },
      { at: 1_700_000_000_500, kind: 'toast', text: 'New message: "meet me at the usual place at 9"' },
      { at: 1_700_000_000_600, kind: 'native', text: `failure group; key ${key}` },
      { at: 1_700_000_000_700, kind: 'connection', text: 'reconnecting' },
      { at: 1_700_000_000_800, kind: 'toast', text: 'Mail from ana.smith@example.org: password: hunter2hunter2' },
    ],
    scrub: ['Ben Carter', 'ana', 'Zoë'],
    at: 1_700_000_001_000,
    ...overrides,
  };
}

test('the report holds the useful parts', () => {
  const report = buildReport(input());
  for (const wanted of [
    'App: 0.6.1', 'OS: Windows NT 10.0', 'Address: voice.example.com:7000', 'Protocol: 2', 'Features: categories, member.leave',
    'Phase: connected', 'Media: on', 'Native session: open', 'rttMs: 34', 'jitterTargetMs: 40', 'concealmentRequests: 3',
    'maxAudioTickUs: 812', 'Microphone: Microphone (USB Audio)', 'Speakers: System default', 'connection: reconnecting',
    'Upload failed', 'is too large',
  ]) assert.ok(report.includes(wanted), `missing ${wanted}`);
  assert.ok(!report.includes('bogus'), 'figures that are not finite numbers are left out');
});

test('the report never holds secrets, message content, other people, codes or file names', () => {
  const report = buildReport(input());
  for (const secret of [
    ticket, token, pass, securityCode, key, 'Ben Carter', 'Ben', 'Carter', 'tuesday demo notes.pdf', 'notes.pdf',
    'meet me at the usual place', 'ana.smith@example.org', 'hunter2hunter2',
  ]) assert.ok(!report.includes(secret), `leaked ${secret}`);
  assert.ok(!/\bana\b/i.test(report), 'a scrubbed name never appears, in any case');
  for (const piece of ['[redacted]', '[person]', '[code]', '[file]', '[text]', '[email]']) assert.ok(report.includes(piece), `no ${piece}`);
});

test('names are scrubbed whole, and short or empty ones are ignored', () => {
  assert.equal(redactText('Zoë joined; Zoey stayed', ['Zoë']), '[person] joined; Zoey stayed');
  assert.equal(redactText('banana split', ['ana']), 'banana split');
  assert.equal(redactText('a b c', ['', ' ', 'a']), 'a b c');
});

test('the host name and plain words survive redaction', () => {
  assert.equal(redactText('voice.example.com refused the connection'), 'voice.example.com refused the connection');
  assert.equal(redactText('The server did not answer in time.'), 'The server did not answer in time.');
});

test('the event ring keeps the last fifty, cut to a sensible length', () => {
  clearDiagnostics();
  for (let index = 0; index < DIAGNOSTIC_EVENTS_MAX + 7; index++) recordDiagnostic('toast', `event ${index}`, index);
  const kept = diagnosticEvents();
  assert.equal(kept.length, DIAGNOSTIC_EVENTS_MAX);
  assert.equal(kept[0].text, 'event 7');
  recordDiagnostic('error', 'x'.repeat(500));
  assert.equal(diagnosticEvents().at(-1)!.text.length, 200);
  clearDiagnostics();
  assert.deepEqual(diagnosticEvents(), []);
});
