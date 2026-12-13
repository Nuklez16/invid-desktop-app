import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  can, canGrant, canServer, canTouchRole, memberCanView, memberColour, nameColour, outranks, rolesOf, safeRole, sendBlockReason, timedOut, type PermissionState,
} from './permissions.ts';
import type { Member, Role } from './types.ts';

const role = (id: string, position: number, extra: Partial<Role> = {}): Role => ({
  id, name: id, colour: null, position, permissions: [], mentionable: false, hoist: false, ...extra,
});

const roles: Role[] = [
  role('everyone', 0, { permissions: ['channel.view', 'text.send'] }),
  role('member', 1, { colour: '#46a758' }),
  role('mod', 2, { colour: '#3e63dd', permissions: ['role.manage', 'member.kick'] }),
  role('lead', 3),
  role('admin', 4, { permissions: ['*'], colour: '#e5484d' }),
];

const state = (extra: Partial<PermissionState> = {}): PermissionState => ({
  me: { id: 1, username: 'ana', avatar: null, admin: false, serverMuted: false, permissions: ['channel.view', 'text.send', 'role.manage', 'member.kick'], roles: ['mod'], timeoutUntil: null },
  roles,
  members: [],
  channelPermissions: { general: ['channel.view', 'text.send'], news: ['channel.view'] },
  channels: [{ id: 'general', name: 'general' }, { id: 'news', name: 'news' }],
  ...extra,
});

test('server and channel permissions read what the server sent', () => {
  const s = state();
  assert.equal(canServer(s, 'role.manage'), true);
  assert.equal(canServer(s, 'member.ban'), false);
  assert.equal(can(s, 'general', 'text.send'), true);
  assert.equal(can(s, 'news', 'text.send'), false);
  // A channel the server sent nothing for falls back to the server permissions.
  assert.equal(can(s, 'thread-1', 'text.send'), true);
  const admin = state({ me: { ...s.me!, admin: true, permissions: ['*'] } });
  assert.equal(can(admin, 'news', 'text.manage'), true);
  assert.equal(canServer(admin, 'server.manage'), true);
});

test('the message box says why it is closed', () => {
  const s = state();
  assert.equal(sendBlockReason(s, 'general'), null);
  assert.equal(sendBlockReason(s, 'news'), "You don't have permission to send messages in #news");
  const now = new Date(2026, 11, 13, 20, 0).getTime();
  const until = new Date(2026, 11, 13, 21, 40).getTime();
  const out = state({ me: { ...s.me!, timeoutUntil: until } });
  assert.equal(timedOut(out, now), true);
  const clock = new Date(until).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  assert.equal(sendBlockReason(out, 'general', now), `You're timed out until ${clock}`);
  assert.equal(timedOut(out, until + 1), false);
});

test('rank: roles below your highest, people below you, permissions you hold', () => {
  const s = state();
  const byId = (id: string) => roles.find((item) => item.id === id)!;
  assert.equal(canTouchRole(s, byId('member')), true);
  assert.equal(canTouchRole(s, byId('everyone')), true);
  assert.equal(canTouchRole(s, byId('mod')), false);
  assert.equal(canTouchRole(s, byId('lead')), false);
  assert.equal(canTouchRole(s, byId('admin')), false);
  assert.equal(outranks(s, { id: 2, roles: ['member'], admin: false }), true);
  assert.equal(outranks(s, { id: 3, roles: ['mod'], admin: false }), false);
  assert.equal(outranks(s, { id: 4, roles: [], admin: true }), false);
  assert.equal(outranks(s, { id: 1, roles: [], admin: false }), false);
  assert.equal(canGrant(s, 'member.kick'), true);
  assert.equal(canGrant(s, 'member.ban'), false);
});

test('a name shows in the colour of its highest coloured role', () => {
  assert.equal(memberColour(roles, { roles: ['member', 'lead'], admin: false }), '#46a758');
  assert.equal(memberColour(roles, { roles: ['member', 'mod'], admin: false }), '#3e63dd');
  assert.equal(memberColour(roles, { roles: [], admin: true }), '#e5484d');
  assert.equal(memberColour(roles, { roles: [], admin: false }), undefined);
  assert.deepEqual(rolesOf(roles, { roles: ['member', 'mod'], admin: false }).map((item) => item.id), ['mod', 'member']);
});

test('who can view a channel, for a new text key: overrides as the server resolves them', () => {
  const members = [
    { id: 2, username: 'ben', avatar: null, channelId: null, muted: false, deafened: false, serverMuted: false, admin: false, away: false, awayMessage: '', roles: ['mod'] },
    { id: 3, username: 'cara', avatar: null, channelId: null, muted: false, deafened: false, serverMuted: false, admin: false, away: false, awayMessage: '', roles: [] },
    { id: 4, username: 'dan', avatar: null, channelId: null, muted: false, deafened: false, serverMuted: false, admin: true, away: false, awayMessage: '', roles: [] },
  ];
  const overrides = {
    staff: [
      { channelId: 'staff', target: 'everyone', allow: [], deny: ['channel.view'] },
      { channelId: 'staff', target: 'mod', allow: ['channel.view'], deny: [] },
    ],
  };
  const view = { roles, members, overrides };
  assert.equal(memberCanView(view, 'staff', 2, true), true);
  assert.equal(memberCanView(view, 'staff', 3, true), false);
  assert.equal(memberCanView(view, 'staff', 4, true), true);
  // Someone offline: unknown when strict, judged by everyone otherwise.
  assert.equal(memberCanView(view, 'staff', 9, true), false);
  assert.equal(memberCanView(view, 'staff', 9, false), false);
  assert.equal(memberCanView(view, 'general', 9, false), true);
  assert.equal(memberCanView(view, 'general', 3, true), true);
});

test('safeRole keeps #rrggbb colours and drops anything else', () => {
  assert.equal(safeRole(role('a', 1, { colour: '#e5484d' })).colour, '#e5484d');
  assert.equal(safeRole(role('a', 1, { colour: '#ABCDEF' })).colour, '#ABCDEF');
  assert.equal(safeRole(role('a', 1)).colour, null);
  for (const colour of ['red', '#fff', '#12345678', 'red; background: url(https://x.example/)', '#123456 ', 'var(--x)', '#12345g', '']) {
    assert.equal(safeRole(role('a', 1, { colour })).colour, null, colour);
  }
  assert.equal(safeRole(role('a', 1, { colour: 7 as unknown as string })).colour, null);
  const kept = role('b', 2, { colour: '#000000' });
  assert.equal(safeRole(kept), kept);
});

test('a name in chat takes its highest coloured role, then the server default, then the theme', () => {
  const roles = [role('everyone', 0), role('plain', 1), role('mod', 2, { colour: '#3e63dd' }), role('dj', 3, { colour: '#d97706' })];
  const member = (id: number, memberRoles: string[]) => ({ id, username: `u${id}`, roles: memberRoles, admin: false }) as unknown as Member;
  const state = {
    roles,
    members: [member(1, ['mod', 'dj']), member(2, ['plain']), member(3, [])],
    knownMembers: [{ userId: 4, roleIds: ['mod'] }],
    server: { nameColour: '#99aab5' as string | null },
  };
  assert.equal(nameColour(state, 1), '#d97706');
  assert.equal(nameColour(state, 2), '#99aab5');
  assert.equal(nameColour(state, 3), '#99aab5');
  // Offline, from the known list; unknown, the default.
  assert.equal(nameColour(state, 4), '#3e63dd');
  assert.equal(nameColour(state, 99), '#99aab5');
  // No default: the theme's colour. Anything but #rrggbb is ignored.
  assert.equal(nameColour({ ...state, server: { nameColour: null } }, 3), undefined);
  assert.equal(nameColour({ ...state, server: { nameColour: 'red;background:url(x)' } }, 3), undefined);
});
