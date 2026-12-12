import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  emptyMentions, extractMentions, hasMentions, matchRank, mentionLimitError, mentionQueryAt, mentionReasons, mentionsEqual,
  mentionsMe, mentionsToText, needsMentionEveryone, parseMention, roleMention, tokenizeMentions, userMention, validRoleId,
} from './mentions.ts';

const resolve = {
  user: (id: number) => (id === 12 ? { name: 'ana' } : undefined),
  role: (id: string) => (id === 'mods' ? { name: 'Moderators', colour: '#f00' } : undefined),
};

test('formats and parses the body syntax', () => {
  assert.equal(userMention(12), '<@12>');
  assert.equal(roleMention('mods'), '<@&mods>');
  assert.deepEqual(parseMention('<@12>'), { type: 'user', id: 12, raw: '<@12>' });
  assert.deepEqual(parseMention('<@&mods>', resolve), { type: 'role', id: 'mods', raw: '<@&mods>', name: 'Moderators', colour: '#f00' });
  assert.deepEqual(parseMention('@everyone'), { type: 'everyone', raw: '@everyone' });
  assert.deepEqual(parseMention('@here'), { type: 'here', raw: '@here' });
  assert.equal(parseMention('<@12> '), null);
  assert.equal(parseMention('<@abc>'), null);
  assert.equal(parseMention('@everyones'), null);
  assert.equal(validRoleId('mods_1-x'), true);
  assert.equal(validRoleId('bad id'), false);
});

test('tokenises a body into text and mentions', () => {
  assert.deepEqual(tokenizeMentions('hi <@12> and <@&mods>, @here!', resolve), [
    { type: 'text', text: 'hi ' },
    { type: 'user', id: 12, raw: '<@12>', name: 'ana', colour: undefined },
    { type: 'text', text: ' and ' },
    { type: 'role', id: 'mods', raw: '<@&mods>', name: 'Moderators', colour: '#f00' },
    { type: 'text', text: ', ' },
    { type: 'here', raw: '@here' },
    { type: 'text', text: '!' },
  ]);
  assert.deepEqual(tokenizeMentions('<@99> <@&gone>', resolve), [
    { type: 'unknown', kind: 'user', id: '99', raw: '<@99>' },
    { type: 'text', text: ' ' },
    { type: 'unknown', kind: 'role', id: 'gone', raw: '<@&gone>' },
  ]);
  assert.deepEqual(tokenizeMentions(''), []);
  assert.deepEqual(tokenizeMentions('plain'), [{ type: 'text', text: 'plain' }]);
});

test('@everyone and @here only as words of their own', () => {
  assert.deepEqual(tokenizeMentions('mail me@here.com or x@everyone'), [{ type: 'text', text: 'mail me@here.com or x@everyone' }]);
  assert.deepEqual(tokenizeMentions('@@here @heres @everyone_x'), [{ type: 'text', text: '@@here @heres @everyone_x' }]);
  assert.equal(tokenizeMentions("(@everyone's)").filter((t) => t.type === 'everyone').length, 1);
});

test('writes mentions as names for notifications', () => {
  assert.equal(mentionsToText('hey <@12>, <@&mods> <@5> @everyone', resolve), 'hey @ana, @Moderators @unknown @everyone');
  assert.equal(mentionsToText('<@12>'), '@unknown');
});

test('extracts the mentions object, each once', () => {
  assert.deepEqual(extractMentions('<@3> <@12> <@3> <@&mods> <@&mods> @here'), { users: [3, 12], roles: ['mods'], everyone: false, here: true });
  assert.deepEqual(extractMentions('nothing here'), emptyMentions());
  assert.equal(hasMentions(extractMentions('nothing')), false);
  assert.equal(hasMentions(extractMentions('@everyone')), true);
  assert.equal(hasMentions(undefined), false);
});

test('limits and the permission a mention needs', () => {
  const many = Array.from({ length: 21 }, (_, i) => `<@${i + 1}>`).join(' ');
  assert.match(mentionLimitError(extractMentions(many))!, /20 people/);
  assert.match(mentionLimitError(extractMentions('<@&a> <@&b> <@&c> <@&d> <@&e> <@&f>'))!, /5 roles/);
  assert.equal(mentionLimitError(extractMentions('<@1> <@&a>')), null);
  const mentionable = (id: string) => id === 'mods';
  assert.equal(needsMentionEveryone(extractMentions('<@&mods> <@1>'), mentionable), false);
  assert.equal(needsMentionEveryone(extractMentions('<@&admins>'), mentionable), true);
  assert.equal(needsMentionEveryone(extractMentions('@here'), mentionable), true);
});

test('mentionsEqual compares as sets; missing is empty', () => {
  assert.equal(mentionsEqual({ users: [1, 2], roles: ['a'], everyone: false, here: false }, { users: [2, 1], roles: ['a'], everyone: false, here: false }), true);
  assert.equal(mentionsEqual(undefined, emptyMentions()), true);
  assert.equal(mentionsEqual(null, { ...emptyMentions(), here: true }), false);
  assert.equal(mentionsEqual({ ...emptyMentions(), users: [1] }, { ...emptyMentions(), users: [1, 1, 2] }), false);
});

test('mentionsMe: by id, role, everyone, and here only while connected', () => {
  const me = { id: 12, roleIds: ['mods'] };
  assert.equal(mentionsMe({ ...emptyMentions(), users: [12] }, me, false), true);
  assert.equal(mentionsMe({ ...emptyMentions(), users: [13] }, me, true), false);
  assert.equal(mentionsMe({ ...emptyMentions(), roles: ['mods'] }, me, false), true);
  assert.equal(mentionsMe({ ...emptyMentions(), roles: ['admins'] }, me, true), false);
  assert.equal(mentionsMe({ ...emptyMentions(), everyone: true }, me, false), true);
  assert.equal(mentionsMe({ ...emptyMentions(), here: true }, me, true), true);
  assert.equal(mentionsMe({ ...emptyMentions(), here: true }, me, false), false);
  assert.equal(mentionsMe(undefined, me, true), false);
  assert.deepEqual(mentionReasons({ users: [12], roles: ['mods'], everyone: true, here: true }, me, true), ['user', 'role', 'everyone', 'here']);
});

test('finds the mention being typed before the caret', () => {
  assert.deepEqual(mentionQueryAt('hi @an', 6), { text: 'an', start: 3, end: 6 });
  assert.deepEqual(mentionQueryAt('@', 1), { text: '', start: 0, end: 1 });
  assert.deepEqual(mentionQueryAt('(@ana', 5), { text: 'ana', start: 1, end: 5 });
  assert.equal(mentionQueryAt('me@an', 5), null);
  assert.equal(mentionQueryAt('@ana bob', 8), null);
  assert.deepEqual(mentionQueryAt('@ana bob', 4), { text: 'ana', start: 0, end: 4 });
});

test('ranks names against the query', () => {
  assert.equal(matchRank('ana', 'ana'), 0);
  assert.equal(matchRank('Anabel', 'ana'), 1);
  assert.equal(matchRank('big_ana', 'ana'), 2);
  assert.equal(matchRank('banana', 'ana'), 3);
  assert.equal(matchRank('bob', 'ana'), null);
  assert.equal(matchRank('bob', ''), 2);
});

test('picker options: people, roles you may mention, then @everyone/@here when allowed', async () => {
  const { mentionOptions } = await import('./mentions.ts');
  const sources = {
    members: [{ id: 1, name: 'ana' }, { id: 2, name: 'Anabel' }, { id: 3, name: 'bob' }],
    roles: [
      { id: 'everyone', name: 'everyone', mentionable: true },
      { id: 'mods', name: 'Moderators', mentionable: true },
      { id: 'admin', name: 'Admin', mentionable: false },
    ],
    canMentionEveryone: false,
  };
  assert.deepEqual(mentionOptions('ana', sources).map((o) => o.token), ['<@1>', '<@2>']);
  assert.deepEqual(mentionOptions('', sources).map((o) => o.token), ['<@1>', '<@2>', '<@3>', '<@&mods>']);
  assert.deepEqual(mentionOptions('z', sources).map((o) => o.token), []);
  assert.deepEqual(mentionOptions('e', sources).map((o) => o.token), ['<@2>', '<@&mods>']);
  const allowed = { ...sources, canMentionEveryone: true };
  assert.deepEqual(mentionOptions('', allowed).map((o) => o.token), ['<@1>', '<@2>', '<@3>', '<@&admin>', '<@&mods>', '@everyone', '@here']);
  assert.deepEqual(mentionOptions('he', allowed).map((o) => o.token), ['@here']);
  assert.equal(mentionOptions('', { ...allowed, limit: 2 }).length, 2);
});
