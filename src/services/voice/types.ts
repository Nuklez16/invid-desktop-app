// What a voice server sends and accepts: protocol version 1, documented in
// docs/protocol.md of the invid-voice-server repository.

import type { Sealed, SealedAttachment } from "./e2ee";

export type { Sealed, SealedAttachment };

export const PROTOCOL = 1;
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
  permissions: string[];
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
  | { status: "ok"; body: string; uid: string; attachments: SealedAttachment[]; verified: boolean }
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

  constructor(code: string, message: string) {
    super(message);
    this.code = code;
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
