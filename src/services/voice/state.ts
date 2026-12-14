// What screens see of a voice server connection: one immutable state object,
// replaced on every change, and the hook that re-renders with it.

import { useEffect, useState } from "preact/hooks";
import { addressOf } from "./bookmarks";
import type { OwnDevice } from "./keys";
import type { MediaStatus, ScreenShare, ShareInfo } from "./media";
import type { Attachment, Ban, Category, Channel, CustomEmoji, Feature, FileLimit, KnownMember, Me, Member, Override, Quality, Role, TextMessage, Thread, VoiceService } from "./types";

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

export { RETRY_LIMIT } from "./reconnect";

/** A lost connection being won back (phase "reconnecting"). */
export interface Reconnect {
  /** The attempt that is waiting or running, from 1. */
  attempt: number;
  /** Whether that attempt is running now; otherwise it is waiting for `nextAt`. */
  trying: boolean;
  /** When the waiting attempt starts (Date.now() ms) and how long the wait is in all; null while trying or offline. */
  nextAt: number | null;
  waitMs: number | null;
  /** The computer has no internet connection: attempts are paused and not counted. */
  offline: boolean;
  /** The server said it was closing (restart or shutdown) before the connection dropped; its message, "" for none. */
  restarting: string | null;
  /** The voice channel to rejoin, by name; null when the person was in none. */
  rejoin: string | null;
}

/**
 * Why a connection ended and stayed ended, shown on the server's page until
 * closed. "gave_up" is also used for a reconnect refused for a reason that
 * will not pass by retrying and has no kind of its own (a protocol mismatch,
 * a changed server identity, a full device list): `message` then says why,
 * and is "" when the attempts simply ran out.
 */
export interface Ended {
  kind: "gave_up" | "kicked" | "banned" | "replaced" | "certificate" | "password";
  /** The server it was, to offer connecting again. */
  server: { name: string; host: string; port: number };
  /** The reason someone gave (kick, ban), why a reconnect was refused, or "". */
  message: string;
  /** For "certificate": the fingerprint the server shows now. */
  fingerprint?: string;
  /** For "password": whether a password was tried and refused. */
  wrong?: boolean;
  /** For "gave_up" after a refusal: its VoiceError code ("device_keys" offers a key reset). */
  code?: string;
}

export interface VoiceState {
  phase: "idle" | "connecting" | "connected" | "reconnecting";
  /** Set exactly while `phase` is "reconnecting". */
  reconnect: Reconnect | null;
  /** Why the last connection ended for good, until dismissed (`dismissEnded`). */
  ended: Ended | null;
  /** The server being connected to, connected, or reconnected to. */
  address?: { host: string; port: number };
  /** nameColour: the server's default name colour (#rrggbb), or null for the theme's. */
  server?: { id: string; name: string; version: string; nameColour?: string | null };
  me?: Me;
  channels: Channel[];
  /** Channel categories, in list order; empty on servers without them. */
  categories: Category[];
  /** Optional features advertised by the server (see `hasFeature`). */
  features: string[];
  members: Member[];
  /** Everyone the server has seen, for the Members panel, once loaded (`listMembers`); null until then. */
  knownMembers: KnownMember[] | null;
  /** Whether the server's voice service is up. Text works without it. */
  service: VoiceService;
  /** The channel this person sits in. */
  channelId: string | null;
  media: MediaStatus;
  mediaError: string;
  muted: boolean;
  deafened: boolean;
  speaking: number[];
  localSpeaking: boolean;
  pushMuted: boolean;
  testingMic: boolean;
  shares: ScreenShare[];
  /** This app's own screen share, what and how, while it runs; null when not sharing. */
  share: ShareInfo | null;
  /** Bumped to open the screen share popover (the toggle_share hotkey). */
  sharePrompt: number;
  text: Record<string, ChannelText>;
  /** Unread text messages by channel, for channels not on screen. */
  unread: Record<string, number>;
  messageLimit: number;
  /** Whether channels take files here, and how large. */
  fileLimit: FileLimit;
  /** Bumped per channel when its files change, so an open list reloads. */
  filesChanged: Record<string, number>;
  /** Hotkeys the system would not register, usually because another app holds them. */
  hotkeysFailed: string[];
  /** Why no hotkey could be system-wide on this desktop, or null. */
  hotkeysNote: string | null;
  /** What the desktop says triggers each combination (Linux's hotkey portal). */
  hotkeysTriggers: Record<string, string>;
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
  /** People whose security keys changed since the last explicit security code confirmation. */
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
  reconnect: null,
  ended: null,
  channels: [],
  categories: [],
  features: [],
  members: [],
  knownMembers: null,
  service: "stopped",
  channelId: null,
  media: "off",
  mediaError: "",
  muted: false,
  deafened: false,
  speaking: [],
  localSpeaking: false,
  pushMuted: false,
  testingMic: false,
  shares: [],
  share: null,
  sharePrompt: 0,
  text: {},
  unread: {},
  messageLimit: 2000,
  fileLimit: { maxBytes: 0, enabled: false },
  filesChanged: {},
  hotkeysFailed: [],
  hotkeysNote: null,
  hotkeysTriggers: {},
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
  private readonly listeners = new Set<(change: Partial<VoiceState>) => void>();

  subscribe(listener: (change: Partial<VoiceState>) => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  set(change: Partial<VoiceState>): void {
    this.state = { ...this.state, ...change };
    for (const listener of this.listeners) listener(change);
  }
}

/** Anything with voice state to watch: the client. */
export interface VoiceSource {
  readonly state: VoiceState;
  subscribe(listener: (change: Partial<VoiceState>) => void): () => void;
}

/** The client's state, re-rendering the component when it changes. */
export function useVoice(client: VoiceSource): VoiceState {
  const [state, setState] = useState(client.state);
  useEffect(() => {
    setState(client.state);
    // Speaking is watched by each affected member row. A level change
    // should not redraw chat, the title bar or the rest of the sidebar.
    return client.subscribe((change) => {
      if ("speaking" in change && Object.keys(change).every((key) => key === "speaking" || key === "localSpeaking")) return;
      setState(client.state);
    });
  }, [client]);
  return state;
}

/** Whether the connected server has an optional ability; screens hide what it lacks. */
export const hasFeature = (state: VoiceState, feature: Feature) => state.features.includes(feature);

export const serverLabel = (state: VoiceState) => state.server?.name ?? (state.address ? addressOf(state.address) : "Voice server");
