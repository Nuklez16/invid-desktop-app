// Mentions in voice-server chat (community.md section 4 of invid-voice-server).
// A message body keeps them as `<@123>` (a person), `<@&roleId>` (a role),
// `@everyone` and `@here`; the app shows them as names. The same set goes
// to the server as metadata beside the sealed message and, sealed inside it,
// under the signature (plaintext v2, see e2ee/message.ts).
//
// Nothing here touches the DOM or storage, so it runs under node's test runner.

import type { MessageMentions } from "./e2ee/message.ts";

/** Who a message mentions: `{ users, roles, everyone, here }`, as the server and the sealed plaintext carry it. */
export type Mentions = MessageMentions;

/** The server refuses a message mentioning more than this many people or roles (`invalid`). */
export const MAX_MENTION_USERS = 20;
export const MAX_MENTION_ROLES = 5;

export const EVERYONE_MENTION = "@everyone";
export const HERE_MENTION = "@here";

/** The body text for a mention of a person. */
export const userMention = (id: number): string => `<@${id}>`;
/** The body text for a mention of a role. */
export const roleMention = (id: string): string => `<@&${id}>`;

/** Role ids as the body carries them: what `<@&…>` accepts. */
const ROLE_ID = /^[A-Za-z0-9_-]{1,64}$/;

/**
 * Every mention in a body. `@everyone` and `@here` count only as words of
 * their own, so `name@here.com` is not one.
 */
const MENTION = /<@(\d{1,15})>|<@&([A-Za-z0-9_-]{1,64})>|(?<![\w@])@(everyone|here)(?![\w])/g;

export const emptyMentions = (): Mentions => ({ users: [], roles: [], everyone: false, here: false });

/** Whether a mentions object names anyone at all (undefined and null do not). */
export function hasMentions(mentions: Mentions | null | undefined): boolean {
  return Boolean(mentions && (mentions.users.length || mentions.roles.length || mentions.everyone || mentions.here));
}

/** Display details for a person or role in a mention. */
export interface MentionTarget {
  name: string;
  /** A CSS colour for the pill, such as a role's colour. */
  colour?: string;
}

/** Looks up the people and roles mentions refer to; undefined for an id the app does not know. */
export interface MentionResolver {
  user?: (id: number) => MentionTarget | undefined;
  role?: (id: string) => MentionTarget | undefined;
}

/** A piece of a body, for rendering. */
export type MentionToken =
  | { type: "text"; text: string }
  | { type: "user"; id: number; raw: string; name?: string; colour?: string }
  | { type: "role"; id: string; raw: string; name?: string; colour?: string }
  | { type: "everyone"; raw: string }
  | { type: "here"; raw: string }
  /** A `<@id>` or `<@&id>` the resolver did not know: shown as "@unknown". */
  | { type: "unknown"; kind: "user" | "role"; id: string; raw: string };

type MentionPiece = Exclude<MentionToken, { type: "text" }>;

function pieceOf(match: RegExpMatchArray, resolve?: MentionResolver): MentionPiece {
  const raw = match[0];
  if (match[1] !== undefined) {
    const id = Number(match[1]);
    if (!Number.isSafeInteger(id) || id <= 0) return { type: "unknown", kind: "user", id: match[1], raw };
    if (!resolve?.user) return { type: "user", id, raw };
    const target = resolve.user(id);
    return target ? { type: "user", id, raw, name: target.name, colour: target.colour } : { type: "unknown", kind: "user", id: match[1], raw };
  }
  if (match[2] !== undefined) {
    const id = match[2];
    if (!resolve?.role) return { type: "role", id, raw };
    const target = resolve.role(id);
    return target ? { type: "role", id, raw, name: target.name, colour: target.colour } : { type: "unknown", kind: "role", id, raw };
  }
  return match[3] === "everyone" ? { type: "everyone", raw } : { type: "here", raw };
}

/**
 * Reads one mention written on its own, such as `<@12>`, `<@&mods>` or
 * `@here`; null for anything else.
 */
export function parseMention(text: string, resolve?: MentionResolver): MentionPiece | null {
  const match = [...text.matchAll(MENTION)][0];
  if (!match || match.index !== 0 || match[0].length !== text.length) return null;
  return pieceOf(match, resolve);
}

/**
 * Splits a body into text and mentions, for rendering. With a resolver, a
 * person or role it does not know is an `unknown` token; without one, people
 * and roles come back without names.
 */
export function tokenizeMentions(body: string, resolve?: MentionResolver): MentionToken[] {
  const tokens: MentionToken[] = [];
  let last = 0;
  for (const match of body.matchAll(MENTION)) {
    const at = match.index!;
    if (at > last) tokens.push({ type: "text", text: body.slice(last, at) });
    tokens.push(pieceOf(match, resolve));
    last = at + match[0].length;
  }
  if (last < body.length) tokens.push({ type: "text", text: body.slice(last) });
  return tokens;
}

/** How a mention reads as plain text: "@ana", "@Moderators", "@everyone", "@unknown". */
export function mentionLabel(token: MentionPiece): string {
  switch (token.type) {
    case "user":
    case "role":
      return `@${token.name ?? "unknown"}`;
    case "everyone":
      return EVERYONE_MENTION;
    case "here":
      return HERE_MENTION;
    default:
      return "@unknown";
  }
}

/** A body with its mentions written as names, for notifications and previews. */
export function mentionsToText(body: string, resolve?: MentionResolver): string {
  return tokenizeMentions(body, resolve ?? { user: () => undefined, role: () => undefined })
    .map((token) => (token.type === "text" ? token.text : mentionLabel(token)))
    .join("");
}

/**
 * The mentions a body makes, each person and role once in the order first
 * written. Not cut to the server's limits: see `mentionLimitError`.
 */
export function extractMentions(body: string): Mentions {
  const users = new Set<number>();
  const roles = new Set<string>();
  let everyone = false;
  let here = false;
  for (const token of tokenizeMentions(body)) {
    if (token.type === "user") users.add(token.id);
    else if (token.type === "role") roles.add(token.id);
    else if (token.type === "everyone") everyone = true;
    else if (token.type === "here") here = true;
  }
  return { users: [...users], roles: [...roles], everyone, here };
}

/** Why the server would refuse these mentions for their number, in words for people; null when within limits. */
export function mentionLimitError(mentions: Mentions): string | null {
  if (mentions.users.length > MAX_MENTION_USERS) return `A message can mention at most ${MAX_MENTION_USERS} people.`;
  if (mentions.roles.length > MAX_MENTION_ROLES) return `A message can mention at most ${MAX_MENTION_ROLES} roles.`;
  return null;
}

/** Whether a mentions object needs `text.mentionEveryone`: @everyone, @here, or a role that is not mentionable. */
export function needsMentionEveryone(mentions: Mentions, mentionable: (roleId: string) => boolean): boolean {
  return mentions.everyone || mentions.here || mentions.roles.some((id) => !mentionable(id));
}

/**
 * Whether two mentions objects name the same people and roles, in any order.
 * Missing (undefined or null) counts as mentioning nobody. Receivers use it to
 * check that the server's metadata and the sealed plaintext agree.
 */
export function mentionsEqual(a: Mentions | null | undefined, b: Mentions | null | undefined): boolean {
  const x = a ?? emptyMentions();
  const y = b ?? emptyMentions();
  const sameSet = <T>(p: T[], q: T[]) => {
    const left = new Set(p);
    const right = new Set(q);
    return left.size === right.size && [...left].every((item) => right.has(item));
  };
  return x.everyone === y.everyone && x.here === y.here && sameSet(x.users, y.users) && sameSet(x.roles, y.roles);
}

/** The person reading: their user id and the roles they hold on this server. */
export interface MentionSelf {
  id: number;
  roleIds: readonly string[];
}

/** How a message reaches someone: by name, through a role, @everyone, or @here. */
export type MentionReason = "user" | "role" | "everyone" | "here";

/**
 * Every way a message mentions this person, most direct first. `@here`
 * counts only while they are connected to the server.
 */
export function mentionReasons(mentions: Mentions | null | undefined, me: MentionSelf, connected: boolean): MentionReason[] {
  if (!mentions) return [];
  const reasons: MentionReason[] = [];
  if (mentions.users.includes(me.id)) reasons.push("user");
  if (mentions.roles.some((role) => me.roleIds.includes(role))) reasons.push("role");
  if (mentions.everyone) reasons.push("everyone");
  if (mentions.here && connected) reasons.push("here");
  return reasons;
}

/** Whether a message mentions this person at all (as the server counts it, section 4). */
export function mentionsMe(mentions: Mentions | null | undefined, me: MentionSelf, connected: boolean): boolean {
  return mentionReasons(mentions, me, connected).length > 0;
}

/** Whether `id` is a role id the `<@&id>` syntax can carry. */
export const validRoleId = (id: string): boolean => ROLE_ID.test(id);

// Typing a mention in a message box

/** The `@word` being typed just before the caret, if any. */
export interface MentionQuery {
  /** What follows the `@`, as typed. */
  text: string;
  /** Where the `@` is in the box's value. */
  start: number;
  /** The caret: the query runs from `start` to here. */
  end: number;
}

/**
 * The mention being typed in `value` with the caret at `caret`: an `@` at
 * the start or after a space or bracket, then up to 32 letters, digits or
 * `_ . -`. Null when the caret is not in one.
 */
export function mentionQueryAt(value: string, caret: number): MentionQuery | null {
  const before = value.slice(0, caret);
  const typed = /(?:^|[\s(\[{"'])@([\p{L}\p{N}_.-]{0,32})$/u.exec(before);
  if (!typed) return null;
  return { text: typed[1], start: caret - typed[1].length - 1, end: caret };
}

/** How well `name` matches what was typed: lower is better; null for no match. */
export function matchRank(name: string, query: string): number | null {
  if (!query) return 2;
  const n = name.toLowerCase();
  const q = query.toLowerCase();
  if (n === q) return 0;
  if (n.startsWith(q)) return 1;
  if (n.split(/[\s_.-]+/).some((word) => word.startsWith(q))) return 2;
  if (n.includes(q)) return 3;
  return null;
}

// What the mention picker offers

/** A person the picker can offer. */
export interface MentionMember {
  id: number;
  name: string;
  avatar?: string | null;
  /** A CSS colour for the name, such as their top role's. */
  colour?: string;
}

/** A role the picker can offer. */
export interface MentionRole {
  id: string;
  name: string;
  colour?: string;
  /** Anyone may mention it; otherwise it needs `text.mentionEveryone`. */
  mentionable: boolean;
}

export interface MentionSources {
  /** People who can see the channel (the picker leaves out none; pass who should be offered). */
  members: MentionMember[];
  roles: MentionRole[];
  /** `text.mentionEveryone` in this channel: @everyone, @here and every role. */
  canMentionEveryone: boolean;
  /** Most suggestions shown; 8 when unset. */
  limit?: number;
}

export type MentionOption =
  | { kind: "user"; token: string; member: MentionMember }
  | { kind: "role"; token: string; role: MentionRole }
  | { kind: "everyone" | "here"; token: string };

/**
 * Suggestions for what follows the `@`: matching people, then roles you may
 * mention, then @everyone and @here when allowed; best matches first within
 * each, as Discord orders them. The built-in everyone role is only offered as
 * @everyone.
 */
export function mentionOptions(query: string, sources: MentionSources): MentionOption[] {
  const limit = sources.limit ?? 8;
  const ranked = <T>(items: T[], name: (item: T) => string) => items
    .map((item) => ({ item, rank: matchRank(name(item), query) }))
    .filter((entry): entry is { item: T; rank: number } => entry.rank !== null)
    .sort((a, b) => a.rank - b.rank || name(a.item).localeCompare(name(b.item)))
    .map((entry) => entry.item);
  const users: MentionOption[] = ranked(sources.members, (member) => member.name)
    .map((member) => ({ kind: "user", token: userMention(member.id), member }));
  const roles: MentionOption[] = ranked(
    sources.roles.filter((role) => role.id !== "everyone" && validRoleId(role.id) && (role.mentionable || sources.canMentionEveryone)),
    (role) => role.name,
  ).map((role) => ({ kind: "role", token: roleMention(role.id), role }));
  const broad: MentionOption[] = sources.canMentionEveryone
    ? (["everyone", "here"] as const)
      .filter((word) => matchRank(word, query) !== null)
      .map((word) => ({ kind: word, token: `@${word}` }))
    : [];
  return [...users, ...roles, ...broad].slice(0, limit);
}
