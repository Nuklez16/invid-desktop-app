// The User List: everyone the server has seen, grouped by whether they are
// connected now. `member.list` says who is known; the live members say who
// is online or away, so presence never comes from the list itself.

import { ADMIN_ROLE, highestPosition, memberColour } from "./permissions.ts";
import type { KnownMember, Member, Role } from "./types.ts";

/** Longest name kept from the server, as a modified one could send any length. */
const NAME_MAX = 64;

/**
 * One entry of `member.list` or `member.known` checked for its shape, or null
 * when it isn't one: names and roles end up in the page and its menus.
 */
export function cleanKnownMember(raw: unknown): KnownMember | null {
  if (!raw || typeof raw !== "object") return null;
  const entry = raw as Record<string, unknown>;
  if (!Number.isSafeInteger(entry.userId) || typeof entry.name !== "string") return null;
  const roleIds = Array.isArray(entry.roleIds) ? entry.roleIds.filter((id): id is string => typeof id === "string") : [];
  const lastSeen = typeof entry.lastSeen === "number" && Number.isFinite(entry.lastSeen) ? entry.lastSeen : null;
  const member: KnownMember = { userId: entry.userId as number, name: entry.name.slice(0, NAME_MAX), roleIds, lastSeen };
  if (typeof entry.timeoutUntil === "number" && Number.isFinite(entry.timeoutUntil)) member.timeoutUntil = entry.timeoutUntil;
  return member;
}

/**
 * The known list after a `presence`: everyone connected before and not now
 * was last seen `now` (the server sends no `member.known` for leaving), and
 * keeps the time-out the live member had. Someone not yet known is added
 * from their live member. The same list back when nobody left.
 */
export function withLeavers(known: KnownMember[], before: readonly Member[], after: readonly Member[], now: number): KnownMember[] {
  const present = new Set(after.map((member) => member.id));
  const gone = new Map(before.filter((member) => !present.has(member.id)).map((member) => [member.id, member]));
  if (!gone.size) return known;
  const left = (member: Member, entry?: KnownMember): KnownMember => {
    const next: KnownMember = entry
      ? { ...entry, lastSeen: now }
      : { userId: member.id, name: member.username, roleIds: [...(member.roles ?? []), ...(member.admin ? [ADMIN_ROLE] : [])], lastSeen: now };
    if (typeof member.timeoutUntil === "number") next.timeoutUntil = member.timeoutUntil;
    return next;
  };
  const next = known.map((entry) => {
    const member = gone.get(entry.userId);
    return member ? left(member, entry) : entry;
  });
  const listed = new Set(known.map((entry) => entry.userId));
  for (const member of gone.values()) if (!listed.has(member.id)) next.push(left(member));
  return next;
}

/** The known list with one person added or replaced (`member.known`). */
export function withKnownMember(known: readonly KnownMember[], member: KnownMember): KnownMember[] {
  const at = known.findIndex((item) => item.userId === member.userId);
  return at < 0 ? [...known, member] : known.map((item, index) => (index === at ? member : item));
}

/** The known list without someone the server no longer knows (`member.forgotten`: banned, or left the server). */
export function withoutKnownMember(known: readonly KnownMember[], userId: number): KnownMember[] {
  return known.filter((member) => member.userId !== userId);
}

/**
 * Someone known but not connected, shaped as a member for the menus and
 * dialogs that take one. Admin is carried by `admin`, as for live members.
 */
export function knownAsMember(known: KnownMember): Member {
  return {
    id: known.userId,
    username: known.name,
    avatar: null,
    channelId: null,
    muted: false,
    deafened: false,
    serverMuted: false,
    admin: known.roleIds.includes(ADMIN_ROLE),
    away: false,
    awayMessage: "",
    roles: known.roleIds.filter((id) => id !== ADMIN_ROLE),
    // For the offline menu's "Time out (until …)…".
    timeoutUntil: known.timeoutUntil ?? null,
  };
}

export type Presence = "online" | "away" | "offline";

export interface UserListEntry {
  id: number;
  name: string;
  presence: Presence;
  /** Connected now: the live member, for its avatar, away message and menu. */
  live: Member | null;
  /** Known only: who they are, for the offline menu. */
  member: Member;
  /** Their name colour, from their highest coloured role; a checked `#rrggbb`. */
  colour?: string;
  lastSeen: number | null;
}

export interface UserListGroups {
  online: UserListEntry[];
  away: UserListEntry[];
  offline: UserListEntry[];
}

/**
 * Everyone known and everyone connected, once each, in three groups: online
 * (connected and not away), away, and offline (known, not connected). Each
 * group is ordered as the sidebar orders roles, highest role first, then by
 * name ignoring case. People connected since the list was fetched are in it
 * even before their `member.known` arrives.
 */
export function groupUsers(known: readonly KnownMember[] | null, live: readonly Member[], roles: readonly Role[]): UserListGroups {
  const connected = new Map(live.map((member) => [member.id, member]));
  const entries: UserListEntry[] = [];
  const rank = new Map<number, number>();
  const add = (member: Member, liveMember: Member | null, lastSeen: number | null) => {
    entries.push({
      id: member.id,
      name: member.username,
      presence: !liveMember ? "offline" : liveMember.away ? "away" : "online",
      live: liveMember,
      member,
      colour: memberColour(roles, member),
      lastSeen,
    });
    rank.set(member.id, highestPosition(roles, member));
  };
  const seen = new Set<number>();
  for (const person of known ?? []) {
    if (seen.has(person.userId)) continue;
    seen.add(person.userId);
    const liveMember = connected.get(person.userId) ?? null;
    // The live member's roles and name are the newest the app has.
    add(liveMember ?? knownAsMember(person), liveMember, person.lastSeen);
  }
  for (const member of live) {
    if (seen.has(member.id)) continue;
    seen.add(member.id);
    add(member, member, null);
  }
  entries.sort((a, b) => rank.get(b.id)! - rank.get(a.id)! || a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) || a.id - b.id);
  const groups: UserListGroups = { online: [], away: [], offline: [] };
  for (const entry of entries) groups[entry.presence].push(entry);
  return groups;
}

/** "Last seen 5 minutes ago": when an offline person was last connected. */
export function lastSeenLabel(at: number, now = Date.now()): string {
  const minutes = Math.max(0, Math.floor((now - at) / 60_000));
  const plural = (count: number, unit: string) => `${count} ${unit}${count === 1 ? "" : "s"} ago`;
  if (minutes < 1) return "Last seen just now";
  if (minutes < 60) return `Last seen ${plural(minutes, "minute")}`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `Last seen ${plural(hours, "hour")}`;
  const days = Math.floor(hours / 24);
  if (days === 1) return "Last seen yesterday";
  if (days < 30) return `Last seen ${plural(days, "day")}`;
  const months = Math.floor(days / 30);
  if (months < 12) return `Last seen ${plural(months, "month")}`;
  return "Last seen over a year ago";
}
