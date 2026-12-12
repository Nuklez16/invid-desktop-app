import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Mentions } from './mentions.ts';
import {
  appDoNotDisturb, cleanServerNotifyPrefs, DEFAULT_SERVER_NOTIFY_PREFS, effectiveNotifyLevel, isChannelMuted, loadServerNotifyPrefs,
  notifyPrefsKey, shouldNotify, updateChannelNotifyPrefs, updateServerNotifyPrefs, voiceNotificationBody, voiceNotificationTitle,
  type NotifyContext, type NotifyMessage, type ServerNotifyPrefs,
} from './notifications.ts';

// A plain in-memory local storage for the settings tests.
const stored = new Map<string, string>();
Object.defineProperty(globalThis, 'localStorage', {
  configurable: true,
  value: {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => void stored.set(key, String(value)),
    removeItem: (key: string) => void stored.delete(key),
  },
});

const none: Mentions = { users: [], roles: [], everyone: false, here: false };
const me = { id: 12, roleIds: ['mods'] };
const prefs = (over: Partial<ServerNotifyPrefs> = {}): ServerNotifyPrefs => ({ ...DEFAULT_SERVER_NOTIFY_PREFS, ...over });
const ctx = (over: Partial<NotifyContext> = {}): NotifyContext => ({
  me, connected: true, prefs: prefs(), visibleChannelId: null, focused: false, dnd: false, ...over,
});
/** A message from someone else; `m` is both the metadata and the sealed mentions. */
const msg = (m: Partial<Mentions> | null, over: Partial<NotifyMessage> = {}): NotifyMessage => {
  const mentions = m ? { ...none, ...m } : undefined;
  return { channelId: 'general', authorId: 7, mentions, sealedMentions: mentions, ...over };
};
const yes = (decision: ReturnType<typeof shouldNotify>) => decision.notify;
const why = (decision: ReturnType<typeof shouldNotify>) => (decision.notify ? 'notify' : decision.reason);

test('levels: only mentions by default, all, nothing', () => {
  assert.equal(why(shouldNotify(msg(null), ctx())), 'level');
  assert.deepEqual(shouldNotify(msg({ users: [12] }), ctx()), { notify: true, mentioned: true, reasons: ['user'] });
  assert.deepEqual(shouldNotify(msg(null), ctx({ prefs: prefs({ level: 'all' }) })), { notify: true, mentioned: false, reasons: [] });
  assert.equal(why(shouldNotify(msg({ users: [12] }), ctx({ prefs: prefs({ level: 'nothing' }) }))), 'level');
  assert.equal(why(shouldNotify(msg({ users: [13] }), ctx())), 'level');
});

test('a channel level overrides the server; default follows it', () => {
  const p = prefs({ level: 'nothing', channels: { general: { level: 'all', muted: false }, quiet: { level: 'default', muted: false } } });
  assert.equal(effectiveNotifyLevel(p, 'general'), 'all');
  assert.equal(effectiveNotifyLevel(p, 'quiet'), 'nothing');
  assert.equal(yes(shouldNotify(msg(null), ctx({ prefs: p }))), true);
  assert.equal(why(shouldNotify(msg({ users: [12] }, { channelId: 'quiet' }), ctx({ prefs: p }))), 'level');
  const q = prefs({ level: 'all', channels: { general: { level: 'mentions', muted: false } } });
  assert.equal(why(shouldNotify(msg(null), ctx({ prefs: q }))), 'level');
  assert.equal(yes(shouldNotify(msg({ roles: ['mods'] }), ctx({ prefs: q }))), true);
});

test('suppressing @everyone/@here and role mentions', () => {
  const p = prefs({ suppressEveryone: true });
  assert.equal(yes(shouldNotify(msg({ everyone: true }), ctx())), true);
  assert.equal(why(shouldNotify(msg({ everyone: true }), ctx({ prefs: p }))), 'suppressed');
  assert.equal(why(shouldNotify(msg({ here: true }), ctx({ prefs: p }))), 'suppressed');
  assert.equal(yes(shouldNotify(msg({ here: true, users: [12] }), ctx({ prefs: p }))), true);
  const r = prefs({ suppressRoles: true });
  assert.equal(why(shouldNotify(msg({ roles: ['mods'] }), ctx({ prefs: r }))), 'suppressed');
  assert.equal(yes(shouldNotify(msg({ roles: ['mods'], everyone: true }), ctx({ prefs: r }))), true);
  // At "All messages" a suppressed mention still notifies, as a plain message.
  assert.deepEqual(shouldNotify(msg({ everyone: true }), ctx({ prefs: prefs({ level: 'all', suppressEveryone: true }) })), { notify: true, mentioned: false, reasons: [] });
});

test('@here only while connected', () => {
  assert.equal(yes(shouldNotify(msg({ here: true }), ctx({ connected: true }))), true);
  assert.equal(yes(shouldNotify(msg({ here: true }), ctx({ connected: false }))), false);
});

test('mentions count only when the sealed ones match the metadata', () => {
  const m = { ...none, users: [12] };
  assert.equal(why(shouldNotify(msg(null, { mentions: m, sealedMentions: undefined }), ctx())), 'level');
  assert.equal(why(shouldNotify(msg(null, { mentions: m, sealedMentions: { ...m, users: [12, 13] } }), ctx())), 'level');
  assert.equal(why(shouldNotify(msg(null, { mentions: undefined, sealedMentions: m }), ctx())), 'level');
  assert.equal(yes(shouldNotify(msg(null, { mentions: { ...m, users: [12] }, sealedMentions: m }), ctx())), true);
});

test('the channel on screen with the window focused does not notify', () => {
  const m = msg({ users: [12] });
  assert.equal(why(shouldNotify(m, ctx({ visibleChannelId: 'general', focused: true }))), 'on-screen');
  assert.equal(yes(shouldNotify(m, ctx({ visibleChannelId: 'general', focused: false }))), true);
  assert.equal(yes(shouldNotify(m, ctx({ visibleChannelId: 'other', focused: true }))), true);
});

test('Do Not Disturb, muted channels and servers, and your own messages', () => {
  const m = msg({ users: [12] });
  assert.equal(why(shouldNotify(m, ctx({ dnd: true }))), 'dnd');
  assert.equal(why(shouldNotify(m, ctx({ prefs: prefs({ muted: true }) }))), 'muted');
  assert.equal(why(shouldNotify(m, ctx({ prefs: prefs({ level: 'all', channels: { general: { level: 'all', muted: true } } }) }))), 'muted');
  assert.equal(why(shouldNotify({ ...m, authorId: 12 }, ctx({ prefs: prefs({ level: 'all' }) }))), 'own');
});

test('an edit notifies only someone it newly mentions', () => {
  const m = msg({ users: [12] });
  assert.equal(yes(shouldNotify({ ...m, edit: { previousMentions: none } }, ctx())), true);
  assert.equal(why(shouldNotify({ ...m, edit: { previousMentions: { ...none, users: [12] } } }, ctx())), 'edit');
  assert.equal(why(shouldNotify({ ...m, edit: { previousMentions: { ...none, everyone: true } } }, ctx())), 'edit');
  assert.equal(why(shouldNotify({ ...msg(null), edit: {} }, ctx({ prefs: prefs({ level: 'all' }) }))), 'edit');
});

test('settings are stored per server, cleaned, and channels at the default are dropped', () => {
  stored.clear();
  assert.deepEqual(loadServerNotifyPrefs('srv1'), DEFAULT_SERVER_NOTIFY_PREFS);
  updateServerNotifyPrefs('srv1', { level: 'all', suppressRoles: true });
  updateChannelNotifyPrefs('srv1', 'general', { muted: true });
  updateChannelNotifyPrefs('srv1', 'news', { level: 'nothing' });
  const p = loadServerNotifyPrefs('srv1');
  assert.equal(p.level, 'all');
  assert.equal(p.suppressRoles, true);
  assert.equal(isChannelMuted(p, 'general'), true);
  assert.equal(effectiveNotifyLevel(p, 'news'), 'nothing');
  assert.deepEqual(loadServerNotifyPrefs('srv2'), DEFAULT_SERVER_NOTIFY_PREFS);
  updateChannelNotifyPrefs('srv1', 'general', { muted: false });
  assert.equal('general' in loadServerNotifyPrefs('srv1').channels, false);
  assert.deepEqual([...stored.keys()], [notifyPrefsKey('srv1')]);
  assert.ok(notifyPrefsKey('srv1').startsWith('invid.voice.notify.'));
  assert.deepEqual(cleanServerNotifyPrefs({ level: 'loud', muted: 'yes', channels: { a: { level: 'x', muted: true }, b: null } }), {
    ...DEFAULT_SERVER_NOTIFY_PREFS, channels: { a: { level: 'default', muted: true } },
  });
  stored.set(notifyPrefsKey('bad'), '{not json');
  assert.deepEqual(loadServerNotifyPrefs('bad'), DEFAULT_SERVER_NOTIFY_PREFS);
});

test('Do Not Disturb is the app-wide mute, only read', () => {
  stored.clear();
  assert.equal(appDoNotDisturb(), false);
  stored.set('invid.prefs', JSON.stringify({ muted: true, sound: true }));
  assert.equal(appDoNotDisturb(), true);
  stored.set('invid.prefs', 'oops');
  assert.equal(appDoNotDisturb(), false);
});

test('title and trimmed body', () => {
  assert.equal(voiceNotificationTitle('LAN', 'general'), 'LAN · #general');
  assert.equal(voiceNotificationBody('ana', ' hi\n\nthere '), 'ana: hi there');
  assert.equal(voiceNotificationBody('ana', ''), 'ana: Sent an attachment');
  const long = voiceNotificationBody('ana', 'x'.repeat(300));
  assert.equal(Array.from(long).length, 140);
  assert.ok(long.endsWith('…'));
});
