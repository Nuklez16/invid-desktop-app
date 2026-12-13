import assert from 'node:assert/strict';
import { test } from 'node:test';
import { categoryIcon, categoryOf, groupChannels, loadCollapsed, nudgedIds, reorderedIds, saveCollapsed, sameGroup } from './channelList.ts';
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
