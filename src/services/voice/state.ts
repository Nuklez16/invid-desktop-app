// What screens see of a voice server connection: one immutable state object,
// replaced on every change, and the hook that re-renders with it.

import { useEffect, useState } from "preact/hooks";
import { addressOf } from "./bookmarks";
import type { OwnDevice } from "./keys";
import type { MediaStatus, ScreenShare, ShareInfo } from "./media";
import type { Attachment, Ban, Category, Channel, CustomEmoji, Feature, FileLimit, Me, Member, Override, Quality, Role, TextMessage, Thread, VoiceService } from "./types";

/**
 * A channel's or thread's text: a window of its history (paging.ts), not all
 * of it. text.ts keeps it; `hasMore` is whether there are older messages.
 */
export interface ChannelText {
  messages: TextMessage[];
  hasMore: boolean;
  loaded: boolean;
  loading: boolean;
  /** Newer messages exist that the window does not hold: it is not at the present. */
  hasAfter: boolean;
  /** Which end a page is loading at, while one is. */
  paging: "older" | "newer" | null;
  /** New messages that came while the window was not at the present, for "Jump to present". */
  newer: number;
  /** The read marker when the channel opened: "New messages" goes before the first message after it. */
  divider: number | null;
  /** Where the list should scroll after a load replaced the window: the bottom, the divider or a message (`seq` tells each apart). */
  anchor: { to: "bottom" | "divider" | "message"; id: number | null; seq: number } | null;
}

/** A thread or channel to show at a message, for the screen that selects channels (text.ts sets it). */
export interface JumpRequest {
  channelId: string;
  messageId: number;
  seq: number;
}

export interface VoiceState {
  phase: "idle" | "connecting" | "connected" | "reconnecting";
  /** The server being connected to or connected. */
  address?: { host: string; port: number };
  server?: { id: string; name: string; version: string };
  me?: Me;
  channels: Channel[];
  /** Channel categories, in list order; empty on servers without them. */
  categories: Category[];
  /** What the server can do beyond protocol 1 (see `hasFeature`). */
  features: string[];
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
  /** Whether this app is sharing its screen; `share` is what and how, while it is. */
  sharing: boolean;
  share: ShareInfo | null;
  /** Bumped to open the screen share popover (the toggle_share hotkey). */
  sharePrompt: number;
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
  /** Every role, bottom (everyone) to top (Admin). */
  roles: Role[];
  /** Permission overrides by channel, for the channels this person can view. */
  overrides: Record<string, Override[]>;
  /** This person's effective channel keys per channel they can view (`["*"]` spelled out for an Admin). */
  channelPermissions: Record<string, string[]>;
  /** The ban list, for people with member.ban once it is loaded; null until then. */
  bans: Ban[] | null;
  /** Read markers by channel or thread; a channel missing is `{ lastReadId: 0, mentions: 0 }`. */
  reads: Record<string, ReadMarker>;
  /**
   * Set when voice moved to another of this person's devices
   * (`voice.elsewhere`): the channel it is in there. Cleared on joining here.
   */
  voiceElsewhere: string | null;
  /** Threads seen, by id (from threads.list and `thread` events); their text is in `text` under the thread id. */
  threads: Record<string, Thread>;
  /** Bumped per channel when its pins change, so an open pins list reloads. */
  pinsChanged: Record<string, number>;
  /** When this person may post again in a channel or thread (ms), after slow mode or a refusal. */
  slowUntil: Record<string, number>;
  /** The latest request to show a message in another channel or thread; the screen selecting channels follows it. */
  jump: JumpRequest | null;
  /** Pokes waiting to be closed, oldest first. */
  pokes: ReceivedPoke[];
}

/** The newest message read in a channel, and how many messages after it mention this person (server's count). */
export interface ReadMarker {
  lastReadId: number;
  mentions: number;
}

/** A poke someone sent this person, shown until they close it. */
export interface ReceivedPoke {
  /** Increasing, for keys. */
  id: number;
  from: { id: number; name: string };
  at: number;
  /** The note, opened; null when there was none. */
  note: string | null;
  /** A note came but this device couldn't open it or check who signed it. */
  unreadable: boolean;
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
  categories: [],
  features: [],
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
  share: null,
  sharePrompt: 0,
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
  roles: [],
  overrides: {},
  channelPermissions: {},
  bans: null,
  reads: {},
  voiceElsewhere: null,
  threads: {},
  pinsChanged: {},
  slowUntil: {},
  jump: null,
  pokes: [],
};

export const EMPTY_TEXT: ChannelText = {
  messages: [], hasMore: false, loaded: false, loading: false, hasAfter: false, paging: null, newer: 0, divider: null, anchor: null,
};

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

/** Whether the connected server has an optional ability; screens hide what it lacks. */
export const hasFeature = (state: VoiceState, feature: Feature) => state.features.includes(feature);

export const serverLabel = (state: VoiceState) => state.server?.name ?? (state.address ? addressOf(state.address) : "Voice server");
