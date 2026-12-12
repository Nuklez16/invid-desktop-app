import assert from 'node:assert/strict';
import { test } from 'node:test';
import { matchesSearch, matchRanges, parseDay, parseSearch, queryIsEmpty, snippet, type SearchItem } from './search.ts';

const NOW = new Date(2026, 11, 13, 15, 30).getTime();
const day = (y: number, m: number, d: number) => new Date(y, m - 1, d).getTime();

test('reads words and filters, with quotes, @ and #', () => {
  const query = parseSearch('Raid "boss fight" from:@Ana in:#General has:image mentions:ben pinned:true', NOW);
  assert.deepEqual(query.words, ['raid', 'boss fight']);
  assert.deepEqual(query.from, ['ana']);
  assert.deepEqual(query.in, ['general']);
  assert.deepEqual(query.has, ['image']);
  assert.deepEqual(query.mentions, ['ben']);
  assert.equal(query.pinned, true);
  assert.deepEqual(query.errors, []);
  assert.deepEqual(parseSearch('from:"big ana" in:"raid night"', NOW).from, ['big ana']);
  assert.deepEqual(parseSearch('from:"big ana" in:"raid night"', NOW).in, ['raid night']);
});

test('dates: before the start of the day, after its end; today and yesterday', () => {
  const query = parseSearch('before:2026-12-01 after:2026-11-02', NOW);
  assert.equal(query.before, day(2026, 12, 1));
  assert.equal(query.after, day(2026, 11, 3));
  assert.equal(parseDay('today', NOW), day(2026, 12, 13));
  assert.equal(parseDay('yesterday', NOW), day(2026, 12, 12));
  assert.equal(parseDay('2026-02-30', NOW), null);
  assert.equal(parseDay('soon', NOW), null);
});

test('says what it cannot read, and treats unknown keys as words', () => {
  assert.match(parseSearch('has:spreadsheet', NOW).errors[0], /has: takes image/);
  assert.match(parseSearch('before:someday', NOW).errors[0], /before: takes a date/);
  assert.match(parseSearch('pinned:maybe', NOW).errors[0], /pinned: takes true or false/);
  assert.deepEqual(parseSearch('time:8pm', NOW).words, ['time:8pm']);
  assert.equal(queryIsEmpty(parseSearch('   ', NOW)), true);
  assert.equal(queryIsEmpty(parseSearch('pinned:true', NOW)), false);
  assert.equal(queryIsEmpty(parseSearch('from:', NOW)), true);
});

const item = (change: Partial<SearchItem> = {}): SearchItem => ({
  body: 'Raid at 9, link https://example.com/plan',
  readable: true,
  authorName: 'ana',
  channelName: 'general',
  attachmentKinds: [],
  createdAt: day(2026, 11, 20),
  pinned: false,
  mentionedNames: ['ben'],
  ...change,
});

test('matches every part of the query', () => {
  const q = (text: string) => parseSearch(text, NOW);
  assert.equal(matchesSearch(q('raid'), item()), true);
  assert.equal(matchesSearch(q('raid dinner'), item()), false);
  assert.equal(matchesSearch(q('raid'), item({ readable: false, body: '' })), false);
  assert.equal(matchesSearch(q('from:ana'), item()), true);
  assert.equal(matchesSearch(q('from:ben'), item()), false);
  assert.equal(matchesSearch(q('in:general raid'), item()), true);
  assert.equal(matchesSearch(q('in:plans'), item({ threadName: 'Plans' })), true);
  assert.equal(matchesSearch(q('in:lobby'), item()), false);
  assert.equal(matchesSearch(q('has:link'), item()), true);
  assert.equal(matchesSearch(q('has:image'), item()), false);
  assert.equal(matchesSearch(q('has:image'), item({ attachmentKinds: ['image'] })), true);
  assert.equal(matchesSearch(q('has:sound'), item({ attachmentKinds: ['audio'] })), true);
  assert.equal(matchesSearch(q('has:file'), item({ attachmentKinds: ['video'] })), true);
  assert.equal(matchesSearch(q('mentions:ben'), item()), true);
  assert.equal(matchesSearch(q('mentions:cat'), item()), false);
  assert.equal(matchesSearch(q('before:2026-11-21'), item()), true);
  assert.equal(matchesSearch(q('before:2026-11-20'), item()), false);
  assert.equal(matchesSearch(q('after:2026-11-19'), item()), true);
  assert.equal(matchesSearch(q('after:2026-11-20'), item()), false);
  assert.equal(matchesSearch(q('pinned:true'), item()), false);
  assert.equal(matchesSearch(q('pinned:true'), item({ pinned: true })), true);
  assert.equal(matchesSearch(q(''), item()), false);
});

test('finds and merges where the words are, and cuts a snippet around the first', () => {
  assert.deepEqual(matchRanges('Raid raid RAID', ['raid']), [[0, 4], [5, 9], [10, 14]]);
  assert.deepEqual(matchRanges('boss fight', ['boss', 'oss f']), [[0, 6]]);
  const long = `${'a '.repeat(200)}needle${' b'.repeat(200)}`;
  const cut = snippet(long, ['needle'], 60);
  assert.ok(cut.text.startsWith('…') && cut.text.endsWith('…'));
  assert.equal(cut.text.slice(cut.ranges[0][0], cut.ranges[0][1]), 'needle');
  assert.deepEqual(snippet('short  text', ['text']), { text: 'short text', ranges: [[6, 10]] });
});
