// What a voice server sends and accepts: protocol version 1, documented in
// docs/protocol.md of the invid-voice-server repository.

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

export interface Channel {
  id: string;
  name: string;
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
}

export interface Me {
  id: number;
  username: string;
  avatar: string | null;
  admin: boolean;
  serverMuted: boolean;
  permissions: string[];
}

export interface TextMessage {
  id: number;
  channelId: string;
  author: { id: number; username: string; avatar: string | null };
  body: string;
  createdAt: number;
  editedAt: number | null;
  deleted: boolean;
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
  constructor(public readonly code: string, message: string) {
    super(message);
  }
}

/**
 * The server's certificate needs the person's say-so: it is self-signed and
 * new (`changed` false), or not the one accepted before (`changed` true).
 */
export class TrustNeeded extends Error {
  constructor(public readonly fingerprint: string, public readonly changed: boolean) {
    super(changed ? "This server's identity has changed." : "This server's identity is not verified.");
  }
}

export class PasswordNeeded extends Error {
  constructor(public readonly wrong: boolean) {
    super(wrong ? "That password is wrong." : "This server needs a password.");
  }
}
