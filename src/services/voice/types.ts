// What a voice server sends and accepts: protocol version 2, documented in
// docs/protocol.md of the invid-voice-server repository.

import type { MessageMentions, Sealed, SealedAttachment } from "./e2ee";

export type { MessageMentions, Sealed, SealedAttachment };

export const PROTOCOL = 2;
export const DEFAULT_PORT = 9987;

export interface ServerInfo {
  protocol: number;
  serverId: string;
  name: string;
  passwordRequired: boolean;
  online: number;
  maxUsers: number;
  version: string;
}

/** Optional server abilities, named in `features` of `/api/info` and `hello`. */
export type Feature = "categories" | "channel.description" | "channel.limit" | "members.list" | "category.image" | "member.leave";

/** The icons a category can carry: Material Symbols names the server accepts. */
export const CATEGORY_ICONS = [
  "folder", "sports_esports", "emoji_events", "campaign", "groups", "shield", "school", "videocam",
  "mic", "star", "bolt", "local_fire_department", "military_tech", "calendar_month", "coffee", "lock",
] as const;

/** A heading that groups channels in the channel list. */
export interface Category {
  id: string;
  name: string;
  /** One of CATEGORY_ICONS. */
  icon: string;
  position: number;
  /** A custom icon set in the server's panel, shown instead of `icon`: a path on the server (`/api/category-icons/…?v=…`). Absent on servers without `category.image`. */
  image?: string | null;
}

/** The longest channel description and the highest user limit the server takes. */
export const DESCRIPTION_MAX = 2000;
export const USER_LIMIT_MAX = 99;

/** Voice channels are joined to talk and keep a chat; text channels only chat, as in Discord. */
export type ChannelKind = "voice" | "text";

export interface Channel {
  id: string;
  name: string;
  /** Set when the channel is made; the server refuses to change it. */
  kind: ChannelKind;
  topic: string;
  position: number;
  /** Target voice bitrate in bits a second (Opus). */
  bitrate: number;
  screenshare: boolean;
  isDefault: boolean;
  /** Seconds between one person's messages; 0 (or missing, on older servers) is off. */
  slowmode?: number;
  /** Null except on threads. */
  parentId?: string | null;
  /** The category it is listed under; null or missing for none. */
  categoryId?: string | null;
  /** Longer text shown in Channel info; links and image links are shown as such. Missing on older servers. */
  description?: string;
  /** How many people a voice channel holds; 0 or missing is no limit. */
  userLimit?: number;
}

/**
 * A thread (community.md section 7): a channel of its own for text, opened
 * beside its parent. Its id works wherever a channel id does for text and keys.
 */
export interface Thread {
  id: string;
  name: string;
  kind: "thread";
  parentId: string;
  /** The message it started from, or null. */
  originId: number | null;
  creatorId: number;
  archived: boolean;
  locked: boolean;
  /** Messages in it, not counting deleted ones. */
  count: number;
  lastAt: number | null;
  createdAt: number;
  /** Its parent's. */
  slowmode?: number;
}

/** The thread started from a message, as the message carries it. */
export interface ThreadRef {
  id: string;
  name: string;
  count: number;
  lastAt: number | null;
}

/** Someone connected to the server, and the channel they sit in. */
export interface Member {
  id: number;
  username: string;
  avatar: string | null;
  channelId: string | null;
  muted: boolean;
  deafened: boolean;
  serverMuted: boolean;
  admin: boolean;
  away: boolean;
  awayMessage: string;
  /** Role ids held, not counting everyone (Admin also shows as `admin`). */
  roles?: string[];
  /** How many of their devices are connected. */
  devices?: number;
  /** When their time-out ends (ms), or null. */
  timeoutUntil?: number | null;
}

/**
 * Someone the server has seen, connected or not (`member.list`, `member.known`).
 * Whether they are online comes from `members`, not from here.
 */
export interface KnownMember {
  userId: number;
  name: string;
  /** Role ids held; Admin is among them. */
  roleIds: string[];
  /** When they were last connected (ms), or null. */
  lastSeen: number | null;
  /** When their time-out ends (ms), when the app knows: carried from the live member who left. */
  timeoutUntil?: number | null;
}

/** How good someone's connection is: ping in milliseconds, loss in percent (null outside a channel). */
export interface Quality {
  ping: number | null;
  loss: number | null;
}

/** A server's own emoji, typed between colons. */
export interface CustomEmoji {
  id: string;
  name: string;
}

/** An image, video or sound sent with a message. */
export interface Attachment {
  id: string;
  kind: "image" | "video" | "audio";
  type: string;
  name: string;
  size: number;
}

export interface Me {
  id: number;
  username: string;
  avatar: string | null;
  admin: boolean;
  serverMuted: boolean;
  /** Server permissions: everyone's and every role's together; `["*"]` for an Admin. */
  permissions: string[];
  /** Role ids held, not counting everyone. */
  roles?: string[];
  /** When this person's time-out ends (ms), or null. */
  timeoutUntil?: number | null;
}

/** A role (community.md section 1): higher `position` is higher. */
export interface Role {
  id: string;
  name: string;
  /** `#rrggbb`, or null for no colour. */
  colour: string | null;
  position: number;
  permissions: string[];
  mentionable: boolean;
  /** Its holders are listed apart from everyone else. */
  hoist: boolean;
}

/** A channel's permission override for everyone or a role: channel keys only. */
export interface Override {
  channelId: string;
  target: string;
  allow: string[];
  deny: string[];
}

/** A file kept in a channel for the people on the server. */
export interface ChannelFile {
  id: string;
  channelId: string;
  /** The placeholder "file" for an encrypted file; its real name is in `meta`. */
  name: string;
  /** The sealed record with the real name, type and key; null for files from before encryption. */
  meta: Sealed | null;
  /** Stored bytes: for an encrypted file, 16 more than the file itself. */
  size: number;
  uploader: { id: number; username: string };
  createdAt: number;
  /** What this app made of `meta`, added by VoiceClient.listFiles. */
  opened?: OpenedFile;
}

/** A channel file's record as this app reads it. */
export type OpenedFile =
  | { status: "ok"; name: string; type: string; key: string; iv: string; verified: boolean }
  | { status: "waiting" }
  | { status: "failed"; reason?: "unshared" }
  | { status: "plain" };

/** The words for a message or file whose keys were never shared with this device. */
export const UNSHARED_TEXT = "The keys for this message were never shared with you";

/** A message's text as this app reads it. */
export type OpenedText =
  | {
    status: "ok"; body: string; uid: string; attachments: SealedAttachment[]; verified: boolean;
    /** The sealed (signed) mentions of a v2 message; undefined for v1, which mentions nobody. */
    mentions?: MessageMentions;
  }
  /** The key for its epoch has not reached this device yet. */
  | { status: "waiting" }
  /** `reason` "unshared": its key was asked for long enough and nobody shared it with this device. */
  | { status: "failed"; reason?: "unshared" }
  /** Sent before encryption: the text is the message's `body`. */
  | { status: "plain" };

/** An image, video or sound to show: an encrypted one carries its key and IV. */
export type MediaItem = Attachment & { key?: string; iv?: string };

export interface FileLimit {
  maxBytes: number;
  enabled: boolean;
}

/** What the server knows about a connected person, as TeamSpeak's client info shows. */
export interface MemberInfo {
  id: number;
  username: string;
  admin: boolean;
  channelId: string | null;
  connectedMs: number;
  idleMs: number;
  /** The server's round trip to their app, in milliseconds. */
  ping: number | null;
  /** How many of their devices are connected. */
  devices?: number;
  /** Their app's own media figures; null when they are not in a channel. */
  stats: {
    bytesSent: number;
    bytesReceived: number;
    /** Bytes a second, lately. */
    rateSent: number;
    rateReceived: number;
    /** Percent of packets lost, lately. */
    lossSent: number;
    lossReceived: number;
    /** What their microphone is encoded at, in bits a second. */
    voiceBitrate: number;
  } | null;
}

export interface TextMessage {
  id: number;
  channelId: string;
  author: { id: number; username: string; avatar: string | null };
  /** Plain text of a message from before encryption; empty for sealed ones. */
  body: string;
  sealed: Sealed | null;
  /** What this app made of `sealed`, added as the message arrives. */
  plain?: OpenedText;
  createdAt: number;
  editedAt: number | null;
  deleted: boolean;
  attachments: Attachment[];
  replyTo: Reply | null;
  reactions: Reaction[];
  /** The mention metadata it was sent or last edited with, as the server keeps it; null for none. */
  mentions?: MessageMentions | null;
  /** When it was pinned (ms), and by whom; null unless pinned. */
  pinnedAt?: number | null;
  pinnedBy?: number | null;
  /** The thread started from it, kept current by `message.updated`. */
  thread?: ThreadRef | null;
}

/** The message a reply answers, as it reads now. */
export interface Reply {
  id: number;
  author: { id: number; username: string };
  body: string;
  sealed: Sealed | null;
  plain?: OpenedText;
  deleted: boolean;
  attachments: number;
}

/** One emoji on a message: the character, or `:name:` for a server emoji, and who gave it. */
export interface Reaction {
  emoji: string;
  userIds: number[];
}

export interface Ban {
  memberId: number;
  username: string;
  reason: string;
  bannedBy: string;
  createdAt: number;
}

export type VoiceService = "running" | "starting" | "stopped" | "failed";

/** A server refusal: `code` is stable, the message is written for people. */
export class VoiceError extends Error {
  readonly code: string;
  /** For `slow_mode`, `slow_down` and `timed_out`: how long until it may be tried again, in ms. */
  readonly retryAfter?: number;
  /** For `timed_out`: when the time-out ends (ms). */
  readonly timeoutUntil?: number;

  constructor(code: string, message: string, extra?: { retryAfter?: unknown; timeoutUntil?: unknown }) {
    super(message);
    this.code = code;
    if (typeof extra?.retryAfter === "number") this.retryAfter = extra.retryAfter;
    if (typeof extra?.timeoutUntil === "number") this.timeoutUntil = extra.timeoutUntil;
  }
}

/**
 * The server's certificate needs the person's say-so: it is self-signed and
 * new (`changed` false), or not the one accepted before (`changed` true).
 */
export class TrustNeeded extends Error {
  readonly fingerprint: string;
  readonly changed: boolean;

  constructor(fingerprint: string, changed: boolean) {
    super(changed ? "This server's identity has changed." : "This server's identity is not verified.");
    this.fingerprint = fingerprint;
    this.changed = changed;
  }
}

export class PasswordNeeded extends Error {
  readonly wrong: boolean;

  constructor(wrong: boolean) {
    super(wrong ? "That password is wrong." : "This server needs a password.");
    this.wrong = wrong;
  }
}
