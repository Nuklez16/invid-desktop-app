import assert from 'node:assert/strict';
import { test } from 'node:test';
import { categoryIcon, categoryOf, dropSlot, groupChannels, loadCollapsed, nudgedIds, reorderedIds, saveCollapsed, sameGroup } from './channelList.ts';
import type { Category, Channel } from './types.ts';

const stored = new Map<string, string>();
Object.defineProperty(globalThis, 'localStorage', {
  configurable: true,
  value: {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => void stored.set(key, String(value)),
    removeItem: (key: string) => void stored.delete(key),
  },
});

const channel = (id: string, kind: Channel['kind'], categoryId: string | null = null): Channel => ({
  id, name: id, kind, topic: '', position: 0, bitrate: 64000, screenshare: true, isDefault: false, categoryId,
});
const categories: Category[] = [
  { id: 'cup', name: 'Cup', icon: 'emoji_events', position: 2 },
  { id: 'games', name: 'Games', icon: 'sports_esports', position: 1 },
];
const channels = [
  channel('general', 'text'),
  channel('lobby', 'voice'),
  channel('scrims', 'text', 'games'),
  channel('comms', 'voice', 'games'),
  channel('rules', 'text', 'games'),
  channel('afk', 'voice'),
  channel('ghost', 'text', 'gone'),
  channel('bracket', 'voice', 'cup'),
];
const ids = channels.map((item) => item.id);

test('groups: loose channels, then categories by position, text before voice', () => {
  const list = groupChannels(channels, categories);
  assert.deepEqual(list.loose.text.map((item) => item.id), ['general', 'ghost']);
  assert.deepEqual(list.loose.voice.map((item) => item.id), ['lobby', 'afk']);
  assert.deepEqual(list.categories.map((group) => group.category.id), ['games', 'cup']);
  assert.deepEqual(list.categories[0].text.map((item) => item.id), ['scrims', 'rules']);
  assert.deepEqual(list.categories[0].voice.map((item) => item.id), ['comms']);
  assert.deepEqual(list.categories[1].text, []);
});

test('a category the server no longer has counts as none', () => {
  assert.equal(categoryOf(channels[6], categories), null);
  assert.equal(categoryOf(channels[2], categories), 'games');
  assert.ok(sameGroup(channels[0], channels[6], categories));
  assert.ok(!sameGroup(channels[0], channels[2], categories));
  assert.ok(!sameGroup(channels[2], channels[3], categories));
});

test('reorder: before or after a channel of the same group, as a full id list', () => {
  assert.deepEqual(reorderedIds(channels, categories, 'rules', 'scrims', 'before'), ['general', 'lobby', 'rules', 'scrims', 'comms', 'afk', 'ghost', 'bracket']);
  assert.deepEqual(reorderedIds(channels, categories, 'lobby', 'afk', 'after'), ['general', 'scrims', 'comms', 'rules', 'afk', 'lobby', 'ghost', 'bracket']);
});

test('reorder: refused across kinds or categories, onto itself, or when nothing changes', () => {
  assert.equal(reorderedIds(channels, categories, 'general', 'lobby', 'before'), null);
  assert.equal(reorderedIds(channels, categories, 'general', 'scrims', 'before'), null);
  assert.equal(reorderedIds(channels, categories, 'comms', 'bracket', 'before'), null);
  assert.equal(reorderedIds(channels, categories, 'general', 'general', 'after'), null);
  assert.equal(reorderedIds(channels, categories, 'scrims', 'rules', 'before'), null);
  assert.equal(reorderedIds(channels, categories, 'nope', 'rules', 'before'), null);
  assert.deepEqual(ids, channels.map((item) => item.id));
});

test('reorder: up and down, to the first and last place, inside a category and among loose channels', () => {
  const group = (list: string[] | null, of: string[]) => list && list.filter((id) => of.includes(id));
  const loose = ['general', 'ghost'];
  const games = ['scrims', 'rules'];
  // Loose text channels: general, ghost (ghost's category is gone).
  assert.deepEqual(group(reorderedIds(channels, categories, 'ghost', 'general', 'before'), loose), ['ghost', 'general']);
  assert.deepEqual(group(reorderedIds(channels, categories, 'general', 'ghost', 'after'), loose), ['ghost', 'general']);
  // Games' text channels, up to the first place and down to the last.
  assert.deepEqual(group(reorderedIds(channels, categories, 'rules', 'scrims', 'before'), games), ['rules', 'scrims']);
  assert.deepEqual(group(reorderedIds(channels, categories, 'scrims', 'rules', 'after'), games), ['rules', 'scrims']);
  // Three in a row: from last to first and back, and into the middle from either end.
  const three = [channel('a', 'voice'), channel('b', 'voice'), channel('c', 'voice')];
  assert.deepEqual(reorderedIds(three, [], 'c', 'a', 'before'), ['c', 'a', 'b']);
  assert.deepEqual(reorderedIds(three, [], 'a', 'c', 'after'), ['b', 'c', 'a']);
  assert.deepEqual(reorderedIds(three, [], 'c', 'b', 'before'), ['a', 'c', 'b']);
  assert.deepEqual(reorderedIds(three, [], 'a', 'b', 'after'), ['b', 'a', 'c']);
  // Next to itself is where it already is.
  assert.equal(reorderedIds(three, [], 'b', 'a', 'after'), null);
  assert.equal(reorderedIds(three, [], 'b', 'c', 'before'), null);
});

test('reorder: up and down across a category is refused either way', () => {
  assert.equal(reorderedIds(channels, categories, 'bracket', 'comms', 'before'), null);
  assert.equal(reorderedIds(channels, categories, 'comms', 'bracket', 'after'), null);
  assert.equal(reorderedIds(channels, categories, 'scrims', 'general', 'before'), null);
  assert.equal(reorderedIds(channels, categories, 'general', 'rules', 'after'), null);
});

test('drop slot: by the middle of each row, gaps and the heading above included', () => {
  // Three 36px rows 4px apart; the second has people under it (its block runs to 140).
  const rows = [
    { id: 'a', top: 100, middle: 118, bottom: 136 },
    { id: 'b', top: 140, middle: 158, bottom: 240 },
    { id: 'c', top: 244, middle: 262, bottom: 280 },
  ];
  assert.deepEqual(dropSlot(rows, 105), { id: 'a', edge: 'before' });
  // The heading or gap just above the first row still reaches the first place; further up, nowhere.
  assert.deepEqual(dropSlot(rows, 85), { id: 'a', edge: 'before' });
  assert.equal(dropSlot(rows, 80), null);
  // The lower half of a row: under it.
  assert.deepEqual(dropSlot(rows, 125), { id: 'a', edge: 'after' });
  // The gap between rows: above the next.
  assert.deepEqual(dropSlot(rows, 138), { id: 'b', edge: 'before' });
  // Over the people of the second channel: past its row, so after it.
  assert.deepEqual(dropSlot(rows, 200), { id: 'b', edge: 'after' });
  assert.deepEqual(dropSlot(rows, 270), { id: 'c', edge: 'after' });
  assert.deepEqual(dropSlot(rows, 295), { id: 'c', edge: 'after' });
  assert.equal(dropSlot(rows, 300), null);
  assert.equal(dropSlot([], 100), null);
});

test('drop slot and reorder together: dragging up and down lands where the line shows', () => {
  const three = [channel('a', 'text'), channel('b', 'text'), channel('c', 'text')];
  const rows = [
    { id: 'a', top: 0, middle: 18, bottom: 36 },
    { id: 'b', top: 40, middle: 58, bottom: 76 },
    { id: 'c', top: 80, middle: 98, bottom: 116 },
  ];
  const land = (moving: string, y: number) => {
    const at = dropSlot(rows, y);
    return at && reorderedIds(three, [], moving, at.id, at.edge);
  };
  // c up: past b's middle, then past a's, then above the list.
  assert.deepEqual(land('c', 50), ['a', 'c', 'b']);
  assert.deepEqual(land('c', 10), ['c', 'a', 'b']);
  assert.deepEqual(land('c', -10), ['c', 'a', 'b']);
  // a down: past b's middle, then past c's, then below the list.
  assert.deepEqual(land('a', 70), ['b', 'a', 'c']);
  assert.deepEqual(land('a', 105), ['b', 'c', 'a']);
  assert.deepEqual(land('a', 125), ['b', 'c', 'a']);
  // Still within reach of its own place: nothing moves.
  assert.equal(land('b', 50), null);
  assert.equal(land('b', 30), null);
});

test('nudge: one place within the group, nothing at its ends', () => {
  assert.deepEqual(nudgedIds(channels, categories, 'rules', -1), ['general', 'lobby', 'rules', 'scrims', 'comms', 'afk', 'ghost', 'bracket']);
  assert.deepEqual(nudgedIds(channels, categories, 'general', 1), ['lobby', 'scrims', 'comms', 'rules', 'afk', 'ghost', 'general', 'bracket']);
  assert.equal(nudgedIds(channels, categories, 'general', -1), null);
  assert.equal(nudgedIds(channels, categories, 'comms', 1), null);
  assert.equal(nudgedIds(channels, categories, 'bracket', -1), null);
});

test('folded categories are kept per server', () => {
  assert.deepEqual(loadCollapsed('a'), []);
  saveCollapsed('a', ['games']);
  assert.deepEqual(loadCollapsed('a'), ['games']);
  assert.deepEqual(loadCollapsed('b'), []);
  stored.set('invid.voice.collapsed.c', '{"bad":1}');
  assert.deepEqual(loadCollapsed('c'), []);
  stored.set('invid.voice.collapsed.d', 'not json');
  assert.deepEqual(loadCollapsed('d'), []);
});

test('a category icon this app does not know shows as a folder', () => {
  assert.equal(categoryIcon('sports_esports'), 'sports_esports');
  for (const icon of ['', 'unknown', 'toString', 'constructor', '__proto__']) assert.equal(categoryIcon(icon), 'folder', icon);
});
