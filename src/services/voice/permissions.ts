// Roles and permissions as the app sees them (community.md section 1 and
// protocol.md "Roles and permissions" in invid-voice-server). The server
// decides everything; these helpers only hide or disable what it would
// refuse, so they read the state it sent: `me.permissions` (server keys),
// `channelPermissions` (your effective channel keys per channel you can
// view), `roles` and every member's `roles`.
//
// Nothing here touches the DOM, so it runs under node's test runner.

import type { Me, Member, Role } from "./types.ts";

export const ALL = "*";
export const EVERYONE_ROLE = "everyone";
export const ADMIN_ROLE = "admin";

export type ChannelKey =
  | "channel.view" | "voice.connect" | "voice.speak" | "voice.screenshare"
  | "text.send" | "text.attach" | "text.react" | "text.mentionEveryone" | "text.manage" | "text.bypassSlowmode" | "thread.create";
export type ServerKey = "channel.manage" | "member.poke" | "member.kick" | "member.move" | "member.mute" | "member.ban" | "role.manage" | "server.manage";
export type PermissionKey = ChannelKey | ServerKey;

export interface PermissionInfo {
  key: PermissionKey;
  label: string;
  /** What it lets someone do, in plain words. */
  hint: string;
}

export interface PermissionGroup {
  label: string;
  keys: PermissionInfo[];
}

/** Channel keys, grouped as the Roles and channel Permissions dialogs show them. */
export const CHANNEL_GROUPS: PermissionGroup[] = [
  {
    label: "General",
    keys: [{ key: "channel.view", label: "View channel", hint: "See the channel, its messages, who is typing and its files. Without it the channel isn't there for them." }],
  },
  {
    label: "Voice",
    keys: [
      { key: "voice.connect", label: "Connect", hint: "Join the voice channel." },
      { key: "voice.speak", label: "Speak", hint: "Be heard in the voice channel." },
      { key: "voice.screenshare", label: "Share screen", hint: "Share a screen, where the channel allows screen sharing." },
    ],
  },
  {
    label: "Text",
    keys: [
      { key: "text.send", label: "Send messages", hint: "Post messages in the channel's chat." },
      { key: "text.attach", label: "Attach files", hint: "Send images, video and sound, and upload channel files." },
      { key: "text.react", label: "Add reactions", hint: "React to messages with emoji." },
      { key: "text.mentionEveryone", label: "Mention @everyone, @here and all roles", hint: "Notify everyone at once, and mention roles that can't normally be mentioned." },
      { key: "thread.create", label: "Start threads", hint: "Start a thread from a message or in the channel." },
      { key: "text.manage", label: "Manage messages", hint: "Delete other people's messages, pin and unpin, and manage threads." },
      { key: "text.bypassSlowmode", label: "Ignore slow mode", hint: "Post without waiting for the channel's slow mode." },
    ],
  },
];

/** Server keys, grouped as the Roles dialog shows them. */
export const SERVER_GROUPS: PermissionGroup[] = [
  {
    label: "Server",
    keys: [
      { key: "channel.manage", label: "Manage channels", hint: "Create, edit, reorder and delete channels, set their permissions and slow mode." },
      { key: "role.manage", label: "Manage roles", hint: "Create, edit and reorder roles below their own highest role, and give them to people." },
      { key: "server.manage", label: "Manage the server", hint: "Change the server's anti-spam settings." },
      { key: "member.poke", label: "Poke people", hint: "Send someone a pop-up with a sound and an optional short note. Everyone can by default." },
    ],
  },
  {
    label: "Moderation",
    keys: [
      { key: "member.kick", label: "Kick people", hint: "Disconnect someone from the server. They can come back." },
      { key: "member.move", label: "Move people", hint: "Move someone to another voice channel or out of voice." },
      { key: "member.mute", label: "Mute and time out people", hint: "Server-mute someone, or stop them posting for a while." },
      { key: "member.ban", label: "Ban people", hint: "Ban and unban people, and see the ban list." },
    ],
  },
];

export const CHANNEL_KEYS: ChannelKey[] = CHANNEL_GROUPS.flatMap((group) => group.keys.map((item) => item.key as ChannelKey));
export const SERVER_KEYS: ServerKey[] = SERVER_GROUPS.flatMap((group) => group.keys.map((item) => item.key as ServerKey));

export const has = (held: readonly string[] | undefined, key: string): boolean => Boolean(held && (held.includes(ALL) || held.includes(key)));

/** What the permission helpers read from the voice state. */
export interface PermissionState {
  me?: Me;
  roles: Role[];
  members: Member[];
  channelPermissions: Record<string, string[]>;
  channels: { id: string; name: string }[];
}

/** Whether this person holds a server key (or is an Admin). */
export function canServer(state: PermissionState, key: ServerKey | string): boolean {
  return has(state.me?.permissions, key);
}

/**
 * Whether this person holds a channel key in a channel. A channel missing
 * from `channelPermissions` (a server from before roles, or a thread) falls
 * back to the server permissions.
 */
export function can(state: PermissionState, channelId: string | null | undefined, key: ChannelKey | string): boolean {
  if (has(state.me?.permissions, ALL)) return true;
  const own = channelId ? state.channelPermissions[channelId] : undefined;
  return own ? has(own, key) : has(state.me?.permissions, key);
}

/** Whether this person is timed out now; `now` for tests. */
export function timedOut(state: Pick<PermissionState, "me">, now = Date.now()): boolean {
  const until = state.me?.timeoutUntil;
  return typeof until === "number" && until > now;
}

const clock = (at: number) => new Date(at).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

/** "21:40", or "Fri 21:40" when not today. */
export function untilLabel(at: number, now = Date.now()): string {
  const day = new Date(at);
  if (day.toDateString() === new Date(now).toDateString()) return clock(at);
  return `${day.toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" })} ${clock(at)}`;
}

/**
 * Why this person can't post in a channel, for the message box ("You're
 * timed out until 21:40"), or null when they can.
 */
export function sendBlockReason(state: PermissionState, channelId: string, now = Date.now()): string | null {
  if (timedOut(state, now)) return `You're timed out until ${untilLabel(state.me!.timeoutUntil!, now)}`;
  if (!can(state, channelId, "text.send")) {
    const name = state.channels.find((channel) => channel.id === channelId)?.name;
    return `You don't have permission to send messages in ${name ? `#${name}` : "this channel"}`;
  }
  return null;
}

// Roles and rank

export const roleById = (roles: readonly Role[], id: string) => roles.find((role) => role.id === id);

/** A person's roles (not everyone), highest first. Admin counts from `admin: true` too. */
export function rolesOf(roles: readonly Role[], member: Pick<Member, "roles" | "admin"> | undefined): Role[] {
  if (!member) return [];
  const ids = new Set(member.roles ?? []);
  if (member.admin) ids.add(ADMIN_ROLE);
  return roles.filter((role) => ids.has(role.id) && role.id !== EVERYONE_ROLE).sort((a, b) => b.position - a.position);
}

/** The colour a person's name shows in: their highest role that has one. */
export function memberColour(roles: readonly Role[], member: Pick<Member, "roles" | "admin"> | undefined): string | undefined {
  return rolesOf(roles, member).find((role) => role.colour)?.colour ?? undefined;
}

const HEX_COLOUR = /^#[0-9a-f]{6}$/i;

/**
 * A name's colour in chat, the same for everyone including you: the
 * person's highest role with a colour (live, or from the known list for
 * someone offline), else the server's default name colour, else undefined
 * for the theme's text colour.
 */
export function nameColour(
  state: { roles: readonly Role[]; members: readonly Member[]; knownMembers: readonly { userId: number; roleIds: string[] }[] | null; server?: { nameColour?: string | null } },
  userId: number,
): string | undefined {
  const live = state.members.find((member) => member.id === userId);
  const known = live ? undefined : state.knownMembers?.find((member) => member.userId === userId);
  const holder = live ?? (known ? { roles: known.roleIds, admin: false } : undefined);
  const fallback = state.server?.nameColour;
  return memberColour(state.roles, holder) ?? (typeof fallback === "string" && HEX_COLOUR.test(fallback) ? fallback : undefined);
}

/**
 * `role` with its colour kept only when it is `#rrggbb`. Colours go into
 * style attributes, so a modified server must not be able to send other CSS.
 */
export function safeRole(role: Role): Role {
  return role.colour === null || (typeof role.colour === "string" && HEX_COLOUR.test(role.colour)) ? role : { ...role, colour: null };
}

/** The position of someone's highest role (0, everyone's, with none). */
export function highestPosition(roles: readonly Role[], member: Pick<Member, "roles" | "admin"> | undefined): number {
  return rolesOf(roles, member)[0]?.position ?? 0;
}

export const isAdmin = (state: Pick<PermissionState, "me">) => Boolean(state.me?.admin) || has(state.me?.permissions, ALL);

/** This person as a member for rank: their roles from `me`. */
const self = (state: PermissionState) => state.me && { roles: state.me.roles ?? state.members.find((m) => m.id === state.me!.id)?.roles, admin: state.me.admin };

/** Whether this person outranks someone: kick, ban, mute, move, time out or change their roles (with the right key). */
export function outranks(state: PermissionState, member: Pick<Member, "id" | "roles" | "admin">): boolean {
  if (!state.me || member.id === state.me.id) return false;
  if (isAdmin(state)) return true;
  return highestPosition(state.roles, member) < highestPosition(state.roles, self(state));
}

/** Whether this person may edit, give, take, reorder or delete a role (with role.manage). */
export function canTouchRole(state: PermissionState, role: Role): boolean {
  // Admin is always the top: only Admins rename or recolour it, and its permissions never change.
  if (role.id === ADMIN_ROLE) return isAdmin(state);
  if (!canServer(state, "role.manage")) return false;
  if (isAdmin(state)) return true;
  return role.position < highestPosition(state.roles, self(state));
}

/** Whether this person may grant a permission in a role: only those they hold themselves. */
export function canGrant(state: PermissionState, key: string): boolean {
  return has(state.me?.permissions, key);
}

// Who else can view a channel, for the recipients of a new text key

/**
 * Whether someone can view a channel, worked out as the server does (server
 * permissions, then the everyone override, then their roles' overrides).
 * Someone not online has unknown roles: `strict` answers false for them,
 * otherwise they are judged by the everyone role alone. Admins always can.
 */
export function memberCanView(
  state: Pick<PermissionState, "roles" | "members"> & { overrides: Record<string, { target: string; allow: string[]; deny: string[] }[]> },
  channelId: string,
  userId: number,
  strict: boolean,
): boolean {
  const member = state.members.find((item) => item.id === userId);
  if (!member && strict) return false;
  if (member?.admin) return true;
  const held = new Set<string>();
  const everyone = roleById(state.roles, EVERYONE_ROLE);
  const mine = rolesOf(state.roles, member);
  for (const role of [...(everyone ? [everyone] : []), ...mine]) for (const key of role.permissions) held.add(key);
  if (held.has(ALL)) return true;
  const overrides = state.overrides[channelId] ?? [];
  const base = overrides.find((override) => override.target === EVERYONE_ROLE);
  if (base) {
    for (const key of base.deny) held.delete(key);
    for (const key of base.allow) held.add(key);
  }
  const ids = new Set(mine.map((role) => role.id));
  const own = overrides.filter((override) => ids.has(override.target));
  for (const key of own.flatMap((override) => override.deny)) held.delete(key);
  for (const key of own.flatMap((override) => override.allow)) held.add(key);
  return held.has("channel.view");
}
