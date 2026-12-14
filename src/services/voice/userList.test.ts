import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { KnownMember, Member, Role } from './types.ts';
import { cleanKnownMember, groupUsers, knownAsMember, lastSeenLabel, memberSections, memberSummary, nameMatches, withKnownMember, withLeavers, withoutKnownMember } from './userList.ts';

const role = (id: string, position: number, colour: string | null = null): Role => ({
  id, name: id, colour, position, permissions: [], mentionable: false, hoist: false,
});

const roles: Role[] = [role('everyone', 0), role('member', 1, '#46a758'), role('mod', 2, '#3e63dd'), role('admin', 3, '#e5484d')];

const known = (userId: number, name: string, roleIds: string[] = [], lastSeen: number | null = 1000): KnownMember => ({ userId, name, roleIds, lastSeen });

const live = (id: number, username: string, extra: Partial<Member> = {}): Member => ({
  id, username, avatar: null, channelId: null, muted: false, deafened: false, serverMuted: false, admin: false, away: false, awayMessage: '', roles: [], ...extra,
});

const names = (entries: { name: string }[]) => entries.map((entry) => entry.name);

test('presence comes from the live members: connected is online, away is away, the rest offline', () => {
  const groups = groupUsers(
    [known(1, 'ana'), known(2, 'bo'), known(3, 'cy')],
    [live(1, 'ana'), live(2, 'bo', { away: true, awayMessage: 'lunch' })],
    roles,
  );
  assert.deepEqual(names(groups.online), ['ana']);
  assert.deepEqual(names(groups.away), ['bo']);
  assert.deepEqual(names(groups.offline), ['cy']);
  assert.equal(groups.away[0].live?.awayMessage, 'lunch');
  assert.equal(groups.offline[0].live, null);
  assert.equal(groups.offline[0].lastSeen, 1000);
});

test('each group is ordered by highest role, then by name ignoring case', () => {
  const groups = groupUsers(
    [known(1, 'zed'), known(2, 'Amy'), known(3, 'bob'), known(4, 'Carl', ['mod']), known(5, 'dee', ['admin']), known(6, 'eve', ['member'])],
    [],
    roles,
  );
  assert.deepEqual(names(groups.offline), ['dee', 'Carl', 'eve', 'Amy', 'bob', 'zed']);
});

test('the live member wins for name and roles; people connected since the fetch are listed too', () => {
  const groups = groupUsers([known(1, 'old name', [])], [live(1, 'new name', { roles: ['mod'] }), live(9, 'newcomer')], roles);
  assert.deepEqual(names(groups.online), ['new name', 'newcomer']);
  assert.equal(groups.online[0].colour, '#3e63dd');
  assert.equal(groups.online[1].lastSeen, null);
});

test('before the list loads, the live members are still shown', () => {
  const groups = groupUsers(null, [live(1, 'ana')], roles);
  assert.deepEqual(names(groups.online), ['ana']);
  assert.deepEqual(groups.offline, []);
});

test('a person listed twice shows once', () => {
  const groups = groupUsers([known(1, 'ana'), known(1, 'ana')], [], roles);
  assert.equal(groups.offline.length, 1);
});

test('offline people take their colour from known roles, Admin included', () => {
  const groups = groupUsers([known(1, 'ana', ['admin']), known(2, 'bo', ['member'])], [], roles);
  assert.deepEqual(groups.offline.map((entry) => entry.colour), ['#e5484d', '#46a758']);
});

test('a known person as a member carries Admin as admin, not as a role', () => {
  const member = knownAsMember(known(4, 'dee', ['admin', 'mod']));
  assert.equal(member.id, 4);
  assert.equal(member.username, 'dee');
  assert.equal(member.admin, true);
  assert.deepEqual(member.roles, ['mod']);
  assert.equal(member.channelId, null);
});

test('entries from the server are checked for their shape', () => {
  assert.deepEqual(cleanKnownMember({ userId: 3, name: 'cy', roleIds: ['mod', 7], lastSeen: 5 }), known(3, 'cy', ['mod'], 5));
  assert.deepEqual(cleanKnownMember({ userId: 3, name: 'cy' }), known(3, 'cy', [], null));
  assert.equal(cleanKnownMember({ userId: '3', name: 'cy' }), null);
  assert.equal(cleanKnownMember({ userId: 3 }), null);
  assert.equal(cleanKnownMember(null), null);
  assert.equal(cleanKnownMember({ userId: 3, name: 'x'.repeat(500) })?.name.length, 64);
  assert.equal(cleanKnownMember({ userId: 3, name: 'cy', lastSeen: Number.NaN })?.lastSeen, null);
});

test('member.known adds a new person or replaces one', () => {
  const list = [known(1, 'ana'), known(2, 'bo')];
  assert.deepEqual(withKnownMember(list, known(3, 'cy')).map((item) => item.name), ['ana', 'bo', 'cy']);
  assert.deepEqual(withKnownMember(list, known(2, 'bob', ['mod'])), [known(1, 'ana'), known(2, 'bob', ['mod'])]);
});

test('last seen reads as relative time', () => {
  const now = Date.UTC(2026, 11, 13, 12);
  const minute = 60_000;
  const day = 24 * 60 * minute;
  assert.equal(lastSeenLabel(now - 20_000, now), 'Last seen just now');
  assert.equal(lastSeenLabel(now + minute, now), 'Last seen just now');
  assert.equal(lastSeenLabel(now - minute, now), 'Last seen 1 minute ago');
  assert.equal(lastSeenLabel(now - 5 * minute, now), 'Last seen 5 minutes ago');
  assert.equal(lastSeenLabel(now - 3 * 60 * minute, now), 'Last seen 3 hours ago');
  assert.equal(lastSeenLabel(now - day, now), 'Last seen yesterday');
  assert.equal(lastSeenLabel(now - 4 * day, now), 'Last seen 4 days ago');
  assert.equal(lastSeenLabel(now - 65 * day, now), 'Last seen 2 months ago');
  assert.equal(lastSeenLabel(now - 400 * day, now), 'Last seen over a year ago');
});

test('people who left are last seen now, keep their time-out, and are added when not yet known', () => {
  const list = [known(1, 'ana', [], 5), known(2, 'bo', [], 5)];
  const before = [live(1, 'ana', { timeoutUntil: 9_000 }), live(2, 'bo'), live(3, 'cy', { roles: ['mod'], admin: true })];
  const after = [live(2, 'bo')];
  const next = withLeavers(list, before, after, 7_000);
  assert.deepEqual(next, [
    { userId: 1, name: 'ana', roleIds: [], lastSeen: 7_000, timeoutUntil: 9_000 },
    { userId: 2, name: 'bo', roleIds: [], lastSeen: 5 },
    { userId: 3, name: 'cy', roleIds: ['mod', 'admin'], lastSeen: 7_000 },
  ]);
  // Nobody left: the same list.
  assert.equal(withLeavers(list, after, after, 7_000), list);
  // The offline menu sees the time-out.
  assert.equal(knownAsMember(next[0]).timeoutUntil, 9_000);
  assert.equal(knownAsMember(next[1]).timeoutUntil, null);
});

test('a time-out sent with a known member is kept', () => {
  assert.equal(cleanKnownMember({ userId: 4, name: 'di', roleIds: [], lastSeen: null, timeoutUntil: 123 })?.timeoutUntil, 123);
  assert.equal(cleanKnownMember({ userId: 4, name: 'di', roleIds: [], lastSeen: null, timeoutUntil: 'x' })?.timeoutUntil, undefined);
});

test('delayed presence after a ban only adds ordinary leavers to the offline list', () => {
  const knownBefore = [known(1, 'ana', [], 5), known(2, 'bo', [], 5)];
  const knownAfter = withoutKnownMember(knownBefore, 1);
  const before = [live(1, 'ana'), live(2, 'bo')];
  assert.deepEqual(withLeavers(knownAfter, before, [], 7000, new Set([1])), [known(2, 'bo', [], 7000)]);
});

test('member.forgotten takes someone who left or was banned off the list, and nobody else', () => {
  const list = [known(1, 'ana'), known(2, 'ben'), known(3, 'cy')];
  assert.deepEqual(withoutKnownMember(list, 2).map((member) => member.userId), [1, 3]);
  assert.deepEqual(withoutKnownMember(list, 9), list);
  assert.equal(list.length, 3, 'the list given is not changed');
});

const labels = (sections: { label: string; entries: { name: string }[] }[]) => sections.map((section) => [section.label, names(section.entries)]);

test('Members by status: Online, Idle and Offline, empty groups left out', () => {
  const groups = groupUsers([known(1, 'ana'), known(3, 'cy')], [live(1, 'ana'), live(2, 'bo', { away: true })], roles);
  assert.deepEqual(labels(memberSections(groups, roles, 'status')), [['Online', ['ana']], ['Idle', ['bo']], ['Offline', ['cy']]]);
  const nobodyIdle = groupUsers([known(1, 'ana')], [], roles);
  assert.deepEqual(labels(memberSections(nobodyIdle, roles, 'status')), [['Offline', ['ana']]]);
});

test('Members by role: highest role first, online before idle before offline, No role last', () => {
  const groups = groupUsers(
    [known(1, 'ana', ['member']), known(2, 'bo', ['mod', 'member']), known(3, 'cy'), known(4, 'dee', ['member'])],
    [live(4, 'dee', { roles: ['member'] }), live(5, 'eve', { admin: true }), live(6, 'fay', { roles: ['member'], away: true })],
    roles,
  );
  assert.deepEqual(labels(memberSections(groups, roles, 'role')), [
    ['admin', ['eve']],
    ['mod', ['bo']],
    ['member', ['dee', 'fay', 'ana']],
    ['No role', ['cy']],
  ]);
  const section = memberSections(groups, roles, 'role')[2];
  assert.equal(section.colour, '#46a758');
});

test('Members search keeps matching names in either grouping, ignoring case and accents', () => {
  const groups = groupUsers([known(1, 'Zoë'), known(2, 'bo', ['mod'])], [live(3, 'ZOEY')], roles);
  assert.deepEqual(labels(memberSections(groups, roles, 'status', ' zoe ')), [['Online', ['ZOEY']], ['Offline', ['Zoë']]]);
  assert.deepEqual(labels(memberSections(groups, roles, 'role', 'nobody')), []);
  assert.equal(nameMatches('anyone', ''), true);
});

test('Members summary counts online and idle as online, and everyone once loaded', () => {
  const groups = groupUsers([known(1, 'ana'), known(3, 'cy')], [live(1, 'ana'), live(2, 'bo', { away: true })], roles);
  assert.equal(memberSummary(groups, true), '2 online · 3 members');
  assert.equal(memberSummary(groups, false), '2 online');
  assert.equal(memberSummary(groupUsers([known(1, 'ana')], [], roles), true), '0 online · 1 member');
});
