// What screens see of a voice server connection: one immutable state object,
// replaced on every change, and the hook that re-renders with it.

import { useEffect, useState } from "preact/hooks";
import { addressOf } from "./bookmarks";
import type { OwnDevice } from "./keys";
import type { MediaStatus, ScreenShare } from "./media";
import type { Attachment, Channel, CustomEmoji, FileLimit, Me, Member, Quality, TextMessage, VoiceService } from "./types";

export interface ChannelText {
  messages: TextMessage[];
  hasMore: boolean;
  loaded: boolean;
  loading: boolean;
}

export interface VoiceState {
  phase: "idle" | "connecting" | "connected" | "reconnecting";
  /** The server being connected to or connected. */
  address?: { host: string; port: number };
  server?: { id: string; name: string; version: string };
  me?: Me;
  channels: Channel[];
  members: Member[];
  /** Whether the server's voice service is up. Text works without it. */
  service: VoiceService;
  /** The channel this person sits in. */
  channelId: string | null;
  media: MediaStatus;
  mediaError: string;
  muted: boolean;
  deafened: boolean;
  speaking: number[];
  shares: ScreenShare[];
  sharing: boolean;
  text: Record<string, ChannelText>;
  /** Unread text messages by channel, for channels not on screen. */
  unread: Record<string, number>;
  /** Why the connection ended (kicked, banned, server closed), until dismissed. */
  notice: string;
  messageLimit: number;
  /** Whether channels take files here, and how large. */
  fileLimit: FileLimit;
  /** Bumped per channel when its files change, so an open list reloads. */
  filesChanged: Record<string, number>;
  /** Hotkeys the system would not register, usually because another app holds them. */
  hotkeysFailed: string[];
  /** Whether this person shows as away, and why. */
  away: boolean;
  awayMessage: string;
  /** Each person's ping and packet loss, by id. */
  quality: Record<number, Quality>;
  /** Who is typing in each channel, by id, until when (performance.now()). */
  typing: Record<string, Record<number, number>>;
  emojis: CustomEmoji[];
  /** The largest image, video and sound the server takes in chat, in bytes; 0 refuses that kind. */
  attachmentLimits: Record<Attachment["kind"], number>;
  /** What happened on the server, newest last, as TeamSpeak's server log shows it. */
  log: LogEntry[];
  /** Whether the server's operator keeps a history device, which can read text history. */
  history: boolean;
  /** People whose security keys changed since this person last looked at their client info. */
  keysChanged: number[];
  /** This person's devices on the server, oldest first. */
  myDevices: OwnDevice[];
  /** Bumped when text keys arrive, so anything waiting for one opens again. */
  keysTick: number;
  /** Whether voice in the channel has its key yet; until then nothing is sent. */
  voiceSecured: boolean;
}

/** What a server log entry is about, for filtering. */
export type LogKind = "people" | "moves" | "status" | "files";

export interface LogEntry {
  /** Increasing, for keys and for counting what is new. */
  seq: number;
  at: number;
  kind: LogKind;
  icon: string;
  /** The person it is about, shown first in their colour. */
  who?: { id: number; name: string };
  text: string;
}

export const IDLE: VoiceState = {
  phase: "idle",
  channels: [],
  members: [],
  service: "stopped",
  channelId: null,
  media: "off",
  mediaError: "",
  muted: false,
  deafened: false,
  speaking: [],
  shares: [],
  sharing: false,
  text: {},
  unread: {},
  notice: "",
  messageLimit: 2000,
  fileLimit: { maxBytes: 0, enabled: false },
  filesChanged: {},
  hotkeysFailed: [],
  away: false,
  awayMessage: "",
  quality: {},
  typing: {},
  emojis: [],
  attachmentLimits: { image: 0, video: 0, audio: 0 },
  log: [],
  history: false,
  keysChanged: [],
  myDevices: [],
  keysTick: 0,
  voiceSecured: false,
};

export const EMPTY_TEXT: ChannelText = { messages: [], hasMore: false, loaded: false, loading: false };

/** Holds the state and tells subscribers when it is replaced. */
export class StateStore {
  state: VoiceState = IDLE;
  private readonly listeners = new Set<() => void>();

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  set(change: Partial<VoiceState>): void {
    this.state = { ...this.state, ...change };
    for (const listener of this.listeners) listener();
  }
}

/** Anything with voice state to watch: the client. */
export interface VoiceSource {
  readonly state: VoiceState;
  subscribe(listener: () => void): () => void;
}

/** The client's state, re-rendering the component when it changes. */
export function useVoice(client: VoiceSource): VoiceState {
  const [state, setState] = useState(client.state);
  useEffect(() => {
    setState(client.state);
    return client.subscribe(() => setState(client.state));
  }, [client]);
  return state;
}

export const serverLabel = (state: VoiceState) => state.server?.name ?? (state.address ? addressOf(state.address) : "Voice server");
