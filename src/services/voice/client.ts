// The app's connection to one self-hosted voice server: the handshake, live
// state over the WebSocket, text, admin requests, and the channel's media.
// Screens read `state` through `useVoice` and call the methods here.

import { useEffect, useState } from "preact/hooks";
import { systemIdleMs } from "../../app/presence";
import type { Session } from "../api/auth";
import { addressOf, loadBookmarks, loadVoicePrefs, onVoicePrefs, saveBookmark, saveVoicePrefs, type Bookmark, type VoicePrefs } from "./bookmarks";
import { Hotkeys } from "./hotkeys";
import { playSound } from "./sounds";
import { b64, decryptFile, encryptFile, utf8, type Commit } from "./e2ee";
import { KeyManager, type OwnDevice } from "./keys";
import { Media, NO_VOICE_ENCRYPTION, type MediaCounters, type MediaStatus, type ScreenShare } from "./media";
import { openTunnel, type Tunnel } from "./tunnel";
import {
  PasswordNeeded,
  PROTOCOL,
  VoiceError,
  type Attachment,
  type Channel,
  type ChannelFile,
  type CustomEmoji,
  type Quality,
  type FileLimit,
  type Me,
  type Member,
  type MemberInfo,
  type MediaItem,
  type OpenedText,
  type Reply,
  type SealedAttachment,
  type ServerInfo,
  type TextMessage,
  type VoiceService,
} from "./types";

const REQUEST_TIMEOUT_MS = 10_000;
const RETRY_MS = [2_000, 5_000, 10_000, 30_000];
/** How often this app tells the server its media figures, for client info. */
const STATS_EVERY_MS = 1_000;
/** How often keys are asked for again while messages on screen wait for them. */
const KEYS_RETRY_MS = 15_000;
/** How often talking is reported as activity, at most. */
const ACTIVITY_EVERY_MS = 10_000;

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

const EXTENSION_TYPES: Record<string, string> = {
  png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp",
  mp4: "video/mp4", webm: "video/webm", mp3: "audio/mpeg", ogg: "audio/ogg", opus: "audio/ogg", wav: "audio/wav", m4a: "audio/mp4",
};

/** How long a typing notice lasts without another. */
const TYPING_SHOWN_MS = 6_000;
/** How often this app says its person is typing, at most. */
const TYPING_EVERY_MS = 2_500;
const LOG_MAX = 200;
/** How often auto-away checks for input. */
const AWAY_CHECK_MS = 15_000;

const IDLE: VoiceState = {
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

/** Bytes an encrypted file has beyond the file itself: AES-GCM's tag. */
const TAG_BYTES = 16;
/** Decrypted attachments kept as blob: URLs, beyond those on screen. */
const BLOBS_KEPT = 48;

/** Whether a file's first bytes are what its type says, before it is encrypted and nobody can check. */
function looksLike(type: string, bytes: Uint8Array): boolean {
  const at = (expected: number[], offset = 0) => expected.every((value, index) => bytes[offset + index] === value);
  const text = (expected: string, offset = 0) => at([...expected].map((char) => char.charCodeAt(0)), offset);
  switch (type) {
    case "image/png": return at([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    case "image/jpeg": return at([0xff, 0xd8, 0xff]);
    case "image/gif": return text("GIF87a") || text("GIF89a");
    case "image/webp": return text("RIFF") && text("WEBP", 8);
    case "video/webm": case "audio/webm": return at([0x1a, 0x45, 0xdf, 0xa3]);
    case "video/mp4": case "audio/mp4": case "audio/x-m4a": return text("ftyp", 4);
    case "audio/mpeg": case "audio/mp3": return text("ID3") || (bytes[0] === 0xff && (bytes[1] & 0xe0) === 0xe0);
    case "audio/ogg": case "video/ogg": return text("OggS");
    case "audio/wav": case "audio/x-wav": case "audio/wave": return text("RIFF") && text("WAVE", 8);
    default: return false;
  }
}

/** A media type safe to give a decrypted blob: the kind it claims, or nothing a page could run. */
function blobType(item: MediaItem): string {
  return new RegExp(`^${item.kind}/[\\w.+-]+$`).test(item.type) ? item.type : "application/octet-stream";
}

const EMPTY_TEXT: ChannelText = { messages: [], hasMore: false, loaded: false, loading: false };

type Frame = Record<string, unknown>;

async function call<T>(url: string, body?: object): Promise<T> {
  let response: Response;
  try {
    response = await fetch(url, {
      method: body ? "POST" : "GET",
      headers: body ? { "Content-Type": "application/json" } : undefined,
      body: body ? JSON.stringify(body) : undefined,
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      credentials: "omit",
    });
  } catch {
    throw new VoiceError("unreachable", "Could not reach that server.");
  }
  const data = await response.json().catch(() => undefined);
  if (!response.ok || !data) {
    throw new VoiceError(data?.error ?? "server_error", data?.message ?? `The server returned an error (${response.status}).`);
  }
  return data as T;
}

export class VoiceClient {
  state: VoiceState = IDLE;
  private readonly listeners = new Set<() => void>();
  private readonly media: Media;
  private readonly hotkeys: Hotkeys;
  private tunnel?: Tunnel;
  private socket?: WebSocket;
  private readonly pending = new Map<number, { resolve: (value: Frame) => void; reject: (error: Error) => void; timer: number }>();
  private nextId = 1;
  /** What to reconnect to. The password is kept only while connected. */
  private target?: { bookmark: Bookmark; password?: string };
  /** The session with this server, for file transfers. */
  private token = "";
  private statsTimer?: number;
  private keysTimer?: number;
  private lastCounters?: { at: number; counters: MediaCounters };
  private lastActivity = 0;
  private retryTimer?: number;
  private retries = 0;
  /** The channel whose text is on screen, so new messages there are read. */
  private viewing: string | null = null;
  /** Called with a short notice the shell shows as a toast. */
  onNotice: (title: string, message: string) => void = () => undefined;
  private readonly keys: KeyManager;
  /** Text events are handled in order, as each waits for its text to be opened. */
  private textQueue: Promise<void> = Promise.resolve();
  private reopenTimers = new Map<string, number>();
  /** Decrypted attachments as blob: URLs, by attachment id, least recently used first. */
  private readonly blobs = new Map<string, { url?: string; promise: Promise<string>; refs: number }>();

  constructor(private readonly session: Session) {
    this.media = new Media({
      status: (media, detail) => this.set({ media, mediaError: media === "failed" ? detail ?? "" : "" }),
      speaking: (speaking) => {
        this.set({ speaking });
        // Talking is activity the server cannot see for itself.
        const me = this.state.me?.id;
        if (me !== undefined && speaking.includes(me) && Date.now() - this.lastActivity > ACTIVITY_EVERY_MS) {
          this.lastActivity = Date.now();
          this.request("activity").catch(() => undefined);
        }
      },
      shares: (shares) => {
        if (shares.length > this.state.shares.length) playSound("share_started");
        this.set({ shares });
      },
      sharing: (sharing) => this.set({ sharing }),
      micUnavailable: (reason) => {
        this.set({ muted: true });
        this.report();
        this.onNotice("Microphone unavailable", reason);
      },
      secured: (voiceSecured) => this.set({ voiceSecured }),
    });
    this.keys = new KeyManager({
      request: <T,>(op: string, data: Record<string, unknown>) => this.request(op, data) as unknown as Promise<T>,
      keysChanged: (ids) => {
        for (const id of ids) {
          const member = this.state.members.find((item) => item.id === id);
          this.logEvent("people", "warning", member ? "'s security keys changed. Check their security code." : "Someone's security keys changed. Check their security code.", member);
        }
        this.set({ keysChanged: [...new Set([...this.state.keysChanged, ...ids])] });
      },
      textKeys: (channelId) => this.keysArrived(channelId),
      historyChanged: (history) => this.set({ history }),
      voiceChannel: () => this.state.channelId,
      voiceKey: (channelId, epoch, key) => {
        if (channelId === this.state.channelId) void this.media.setKey(key, epoch % 16);
      },
    });
    this.hotkeys = new Hotkeys((action, down) => this.hotkey(action, down));
    // Settings saved anywhere in the app take effect at once.
    onVoicePrefs((prefs) => {
      void this.media.applyPrefs(prefs);
      if (this.state.phase === "connected") this.bindHotkeys(prefs);
    });
  }

  private bindHotkeys(prefs: VoicePrefs = loadVoicePrefs()): void {
    void this.hotkeys.bind(prefs.hotkeys, prefs.globalHotkeys).then(() => {
      if (this.hotkeys.failed.length === this.state.hotkeysFailed.length && this.hotkeys.failed.every((keys) => this.state.hotkeysFailed.includes(keys))) return;
      this.set({ hotkeysFailed: [...this.hotkeys.failed] });
    });
  }

  /** A bound key was pressed, or let go for the actions that are held. */
  private hotkey(action: string, down: boolean): void {
    const prefs = loadVoicePrefs();
    const cycle = async (kind: "audioinput" | "audiooutput", key: "inputId" | "outputId", what: string) => {
      const devices = (await navigator.mediaDevices?.enumerateDevices().catch(() => []) ?? [])
        .filter((device) => device.kind === kind && device.deviceId && device.deviceId !== "default" && device.deviceId !== "communications");
      if (devices.length === 0) return;
      const next = devices[(devices.findIndex((device) => device.deviceId === prefs[key]) + 1) % devices.length];
      saveVoicePrefs({ ...prefs, [key]: next.deviceId });
      this.onNotice(what, next.label || "Switched");
    };
    switch (action) {
      case "ptt":
        this.media.setTalkKey(down);
        if (prefs.transmit === "ptt" && !this.state.muted) playSound(down ? "ptt_on" : "ptt_off");
        break;
      case "push_mute":
        this.media.setMuteKey(down);
        break;
      case "toggle_mute":
        if (!this.state.me?.serverMuted) this.setMuted(!this.state.muted);
        break;
      case "toggle_deafen":
        this.setDeafened(!this.state.deafened);
        break;
      case "next_input":
        void cycle("audioinput", "inputId", "Microphone");
        break;
      case "next_output":
        void cycle("audiooutput", "outputId", "Speakers");
        break;
      case "toggle_transmit": {
        const transmit = prefs.transmit === "ptt" ? "voice" : "ptt";
        saveVoicePrefs({ ...prefs, transmit });
        this.onNotice("Microphone", transmit === "ptt" ? "Push to talk" : "Voice activation");
        break;
      }
      case "toggle_streams":
        this.onNotice("Screen shares", this.media.toggleStreamsMuted() ? "Sound muted" : "Sound on");
        break;
      case "volume_up":
      case "volume_down": {
        const outputVolume = Math.min(1, Math.max(0, Math.round((prefs.outputVolume + (action === "volume_up" ? 0.1 : -0.1)) * 10) / 10));
        saveVoicePrefs({ ...prefs, outputVolume });
        break;
      }
      case "toggle_share":
        if (this.state.media === "on") void this.setSharing(!this.state.sharing).catch(() => undefined);
        break;
      case "toggle_away":
        this.setAway(!this.state.away, loadVoicePrefs().awayMessage);
        break;
      case "disconnect":
        void this.disconnect();
        break;
      default:
        break;
    }
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  private set(change: Partial<VoiceState>): void {
    this.state = { ...this.state, ...change };
    for (const listener of this.listeners) listener();
  }

  get connected(): boolean {
    return this.state.phase === "connected";
  }

  can(action: string): boolean {
    const held = this.state.me?.permissions ?? [];
    return held.includes("*") || held.includes(action);
  }

  // Connecting

  /**
   * Connects to a server. Rejects with TrustNeeded when its certificate has
   * to be confirmed (connect again with the fingerprint as `pin`) and with
   * PasswordNeeded when it wants a password.
   */
  async connect(bookmark: Bookmark, password?: string): Promise<void> {
    await this.disconnect();
    this.set({ ...IDLE, phase: "connecting", address: { host: bookmark.host, port: bookmark.port } });
    try {
      await this.handshake(bookmark, password);
    } catch (failure) {
      this.teardown();
      this.set(IDLE);
      throw failure;
    }
  }

  private async handshake(bookmark: Bookmark, password?: string): Promise<void> {
    const tunnel = (this.tunnel = await openTunnel(bookmark.host, bookmark.port, bookmark.pin));
    const info = await call<ServerInfo>(`${tunnel.http}/api/info`);
    if (info.protocol !== PROTOCOL) {
      throw new VoiceError("protocol", info.protocol > PROTOCOL
        ? "This server needs a newer version of Invid Desktop."
        : "This server runs an older version that this app can no longer connect to.");
    }
    if (info.passwordRequired && !password) throw new PasswordNeeded(false);
    // A voice pass works only on the server it names. A server claiming the id
    // of another saved server, or changing its own, could be trying to get a
    // pass it can replay there, so it gets none.
    if (bookmark.serverId && bookmark.serverId !== info.serverId) {
      throw new VoiceError("identity", "This server's identity changed since you last connected. Remove it and add it again only if its owner says they rebuilt it.");
    }
    const claimed = loadBookmarks().find((other) => other.serverId === info.serverId && addressOf(other) !== addressOf(bookmark));
    if (claimed) {
      throw new VoiceError("identity", `This server claims to be ${claimed.name} (${addressOf(claimed)}). It was not contacted further.`);
    }

    const { pass } = await this.session.request<{ pass: string }>("/voice/pass", { body: { serverId: info.serverId } });
    let token: string;
    try {
      ({ token } = await call<{ token: string }>(`${tunnel.http}/api/session`, { pass, password }));
    } catch (failure) {
      if (failure instanceof VoiceError && (failure.code === "wrong_password" || failure.code === "password_required")) {
        throw new PasswordNeeded(failure.code === "wrong_password");
      }
      throw failure;
    }

    const hello = await this.open(`${tunnel.ws}/api/ws?token=${encodeURIComponent(token)}`);
    this.token = token;
    // This computer's device for the server, registered on every connect, and everyone else's, pinned.
    const bundle = await this.keys.start(bookmark.host, bookmark.port, (hello.me as Me).id);
    await this.keys.setDevices(hello.devices);
    this.set({ myDevices: this.keys.ownDevices() });
    this.keys.setHistory(hello.history ?? null);
    await this.request("device.register", { bundle }).catch((failure) => {
      this.onNotice("Encryption isn't ready", failure instanceof Error ? failure.message : "This device could not be registered with the server.");
    });
    window.clearInterval(this.statsTimer);
    this.statsTimer = window.setInterval(() => void this.reportStats(), STATS_EVERY_MS);
    window.clearInterval(this.keysTimer);
    this.keysTimer = window.setInterval(() => this.retryWaiting(), KEYS_RETRY_MS);
    const saved: Bookmark = { host: bookmark.host, port: bookmark.port, name: info.name, pin: tunnel.pin, serverId: info.serverId };
    saveBookmark(saved);
    this.target = { bookmark: saved, password };
    this.retries = 0;
    const limits = hello.limits as { message?: number; file?: FileLimit; attachments?: VoiceState["attachmentLimits"] } | undefined;
    // Mute and deafen carry over from last time, as in TeamSpeak.
    const prefs = loadVoicePrefs();
    const kept = prefs.rememberMute ? { muted: prefs.muted, deafened: prefs.deafened } : { muted: false, deafened: false };
    this.set({
      ...kept,
      away: false,
      awayMessage: "",
      attachmentLimits: limits?.attachments ?? IDLE.attachmentLimits,
      emojis: (hello.emojis as CustomEmoji[] | undefined) ?? [],
      phase: "connected",
      server: hello.server as VoiceState["server"],
      me: hello.me as Me,
      channels: hello.channels as Channel[],
      members: hello.members as Member[],
      service: hello.voice as VoiceService,
      messageLimit: limits?.message ?? IDLE.messageLimit,
      fileLimit: limits?.file ?? IDLE.fileLimit,
      notice: "",
      history: Boolean(hello.history),
    });
    this.bindHotkeys();
    this.report();
    this.watchAway();
    this.logEvent("people", "link", `Connected to ${(hello.server as { name?: string })?.name ?? "the server"}`);
    playSound("connected");
  }

  // Server log

  private logSeq = 0;

  private logEvent(kind: LogKind, icon: string, text: string, who?: Member): void {
    if (loadVoicePrefs().logMuted) return;
    const entry: LogEntry = { seq: ++this.logSeq, at: Date.now(), kind, icon, text, who: who && { id: who.id, name: who.username } };
    this.set({ log: [...this.state.log, entry].slice(-LOG_MAX) });
  }

  /** Empties the server log on this computer. */
  clearLog(): void {
    this.set({ log: [] });
  }

  private channelName(id: string | null): string {
    return this.state.channels.find((channel) => channel.id === id)?.name ?? "a channel";
  }

  /** Writes what changed between two presence lists to the server log. */
  private logPresence(before: Member[], after: Member[]): void {
    const was = new Map(before.map((member) => [member.id, member]));
    const now = new Map(after.map((member) => [member.id, member]));
    for (const member of after) {
      const old = was.get(member.id);
      if (!old) this.logEvent("people", "person_add", "connected", member);
      else if (old.channelId !== member.channelId) {
        this.logEvent("moves", member.channelId ? "swap_horiz" : "logout", member.channelId ? `joined ${this.channelName(member.channelId)}` : `left ${this.channelName(old.channelId)}`, member);
      } else if (old.away !== member.away) {
        this.logEvent("status", "schedule", member.away ? `is away${member.awayMessage ? `: ${member.awayMessage}` : ""}` : "is back", member);
      } else if (old.serverMuted !== member.serverMuted) {
        this.logEvent("status", "mic", `was ${member.serverMuted ? "muted" : "unmuted"} by an admin`, member);
      }
    }
    for (const member of before) if (!now.has(member.id)) this.logEvent("people", "person_remove", "disconnected", member);
  }

  // Away

  private awayTimer?: number;
  private lastInput = Date.now();
  /** Mute and deafen before going away automatically, to restore on return. */
  private beforeAway?: { muted: boolean; deafened: boolean };
  private autoAway = false;
  private readonly sawInput = () => { this.lastInput = Date.now(); };

  /** Goes away after the person leaves the computer, and comes back when they return. */
  private watchAway(): void {
    window.clearInterval(this.awayTimer);
    for (const type of ["pointerdown", "keydown"]) window.addEventListener(type, this.sawInput, { passive: true, capture: true });
    this.awayTimer = window.setInterval(() => void this.checkAway(), AWAY_CHECK_MS);
  }

  private async checkAway(): Promise<void> {
    if (this.state.phase !== "connected") return;
    const minutes = loadVoicePrefs().autoAwayMinutes;
    const idle = Math.min((await systemIdleMs()) ?? Infinity, Date.now() - this.lastInput, Date.now() - this.lastActivity);
    if (!this.state.away && minutes > 0 && idle >= minutes * 60_000) this.setAway(true, loadVoicePrefs().awayMessage, true);
    else if (this.state.away && this.autoAway && idle < AWAY_CHECK_MS) this.setAway(false);
  }

  /** Shows this person as away (or back). `automatic` is for auto-away, which undoes itself on return. */
  setAway(away: boolean, message = "", automatic = false): void {
    if (away === this.state.away && message === this.state.awayMessage) return;
    const prefs = loadVoicePrefs();
    this.autoAway = away && automatic;
    if (away && prefs.awayMutes && !this.state.away) {
      this.beforeAway = { muted: this.state.muted, deafened: this.state.deafened };
      this.set({ away, awayMessage: message.trim().slice(0, 80) });
      this.setMuted(true);
      this.setDeafened(true);
    } else if (!away && this.beforeAway) {
      const { muted, deafened } = this.beforeAway;
      this.beforeAway = undefined;
      this.set({ away: false, awayMessage: "" });
      this.setDeafened(deafened);
      this.setMuted(muted);
    } else {
      this.set({ away, awayMessage: away ? message.trim().slice(0, 80) : "" });
      this.report();
    }
  }

  // Typing

  private typedAt = 0;
  private typingTimer?: number;

  /** Called as the person types in a channel's message box. */
  typing(channelId: string): void {
    const now = Date.now();
    if (now - this.typedAt < TYPING_EVERY_MS) return;
    this.typedAt = now;
    this.request("typing", { channelId }).catch(() => undefined);
  }

  private someoneTyping(channelId: string, userId: number): void {
    const channel = { ...this.state.typing[channelId], [userId]: performance.now() + TYPING_SHOWN_MS };
    this.set({ typing: { ...this.state.typing, [channelId]: channel } });
    window.clearTimeout(this.typingTimer);
    this.typingTimer = window.setTimeout(() => this.pruneTyping(), TYPING_SHOWN_MS + 50);
  }

  private stoppedTyping(channelId: string, userId: number): void {
    if (!this.state.typing[channelId]?.[userId]) return;
    const { [userId]: _gone, ...rest } = this.state.typing[channelId];
    this.set({ typing: { ...this.state.typing, [channelId]: rest } });
  }

  private pruneTyping(): void {
    const now = performance.now();
    const typing: VoiceState["typing"] = {};
    let next = Infinity;
    for (const [channelId, people] of Object.entries(this.state.typing)) {
      const left = Object.entries(people).filter(([, until]) => until > now);
      if (left.length) typing[channelId] = Object.fromEntries(left);
      for (const [, until] of left) next = Math.min(next, until);
    }
    this.set({ typing });
    if (next !== Infinity) this.typingTimer = window.setTimeout(() => this.pruneTyping(), next - now + 50);
  }

  /** Opens the live connection and resolves with the server's `hello`. */
  private open(url: string): Promise<Frame> {
    return new Promise((resolve, reject) => {
      const socket = new WebSocket(url);
      this.socket = socket;
      let greeted = false;
      const timer = window.setTimeout(() => {
        if (!greeted) socket.close();
      }, REQUEST_TIMEOUT_MS);
      socket.onmessage = (event) => {
        let frame: Frame;
        try {
          frame = JSON.parse(String(event.data)) as Frame;
        } catch {
          return;
        }
        if (!greeted && frame.event === "hello") {
          greeted = true;
          clearTimeout(timer);
          resolve(frame);
        } else if (greeted && this.socket === socket) {
          this.receive(frame);
        }
      };
      socket.onclose = () => {
        clearTimeout(timer);
        if (!greeted) reject(new VoiceError("unreachable", "The server closed the connection."));
        else if (this.socket === socket) this.lost();
      };
    });
  }

  /** Ends the connection for good and forgets the server. */
  async disconnect(): Promise<void> {
    this.target = undefined;
    clearTimeout(this.retryTimer);
    if (this.state.phase === "connected") playSound("disconnected");
    this.teardown();
    this.dropBlobs();
    await this.media.leave();
    if (this.state.phase !== "idle") this.set({ ...IDLE, notice: this.state.notice });
  }

  private teardown(): void {
    const socket = this.socket;
    this.socket = undefined;
    socket?.close();
    for (const { reject, timer } of this.pending.values()) {
      clearTimeout(timer);
      reject(new VoiceError("disconnected", "The connection to the server was lost."));
    }
    this.pending.clear();
    window.clearInterval(this.statsTimer);
    this.statsTimer = undefined;
    window.clearInterval(this.keysTimer);
    this.keysTimer = undefined;
    this.lastCounters = undefined;
    this.hotkeys.stop();
    window.clearInterval(this.awayTimer);
    for (const type of ["pointerdown", "keydown"]) window.removeEventListener(type, this.sawInput, { capture: true });
    this.beforeAway = undefined;
    this.token = "";
    this.tunnel?.close();
    this.tunnel = undefined;
    this.keys.stop();
    this.keys.forgetVoice();
    for (const timer of this.reopenTimers.values()) clearTimeout(timer);
    this.reopenTimers.clear();
  }

  /** Lets go of every decrypted attachment, once the server is left for good. */
  private dropBlobs(): void {
    for (const entry of this.blobs.values()) if (entry.url) URL.revokeObjectURL(entry.url);
    this.blobs.clear();
  }

  /** The connection dropped without anyone asking: keep trying to return. */
  private lost(): void {
    const target = this.target;
    const channelId = this.state.channelId;
    if (this.state.phase === "connected") playSound("connection_lost");
    this.teardown();
    void this.media.leave();
    if (!target) return;
    this.set({ phase: "reconnecting", channelId: null, speaking: [], members: [] });
    const delay = RETRY_MS[Math.min(this.retries, RETRY_MS.length - 1)];
    this.retries += 1;
    this.retryTimer = window.setTimeout(() => {
      this.handshake(target.bookmark, target.password).then(
        () => (channelId ? this.join(channelId).catch(() => undefined) : undefined),
        (failure) => {
          this.teardown();
          // A refusal will not change by asking again; anything else might.
          if (failure instanceof VoiceError && failure.code !== "unreachable" && failure.code !== "server_error" && failure.code !== "full") {
            this.end(failure.message);
          } else if (this.target === target) {
            this.lost();
          }
        },
      );
    }, delay);
  }

  /** The server ended the connection on purpose. */
  private end(notice: string): void {
    this.target = undefined;
    clearTimeout(this.retryTimer);
    this.teardown();
    this.dropBlobs();
    void this.media.leave();
    this.set({ ...IDLE, notice });
  }

  // Requests and events

  private request<T extends Frame = Frame>(op: string, data: Frame = {}): Promise<T> {
    const socket = this.socket;
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      return Promise.reject(new VoiceError("disconnected", "You are not connected to the server."));
    }
    const id = this.nextId++;
    return new Promise<T>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        this.pending.delete(id);
        reject(new VoiceError("timeout", "The server did not answer in time."));
      }, REQUEST_TIMEOUT_MS);
      this.pending.set(id, { resolve: resolve as (value: Frame) => void, reject, timer });
      socket.send(JSON.stringify({ id, op, ...data }));
    });
  }

  private receive(frame: Frame): void {
    if (typeof frame.re === "number") {
      const waiting = this.pending.get(frame.re);
      if (!waiting) return;
      this.pending.delete(frame.re);
      clearTimeout(waiting.timer);
      if (frame.ok) waiting.resolve(frame);
      else waiting.reject(new VoiceError(String(frame.error ?? "server_error"), String(frame.message ?? "The server refused that.")));
      return;
    }
    const reason = typeof frame.reason === "string" ? frame.reason : "";
    switch (frame.event) {
      case "channels": {
        const channels = frame.channels as Channel[];
        const known = new Set(channels.map((channel) => channel.id));
        const keep = <T,>(record: Record<string, T>) => Object.fromEntries(Object.entries(record).filter(([id]) => known.has(id)));
        // A change to the voice quality of the channel the person is in applies at once.
        const mine = this.state.channelId;
        const before = this.state.channels.find((channel) => channel.id === mine)?.bitrate;
        const after = channels.find((channel) => channel.id === mine)?.bitrate;
        if (after !== undefined && after !== before) void this.media.setBitrate(after);
        this.set({ channels, text: keep(this.state.text), unread: keep(this.state.unread) });
        break;
      }
      case "typing":
        if (typeof frame.channelId === "string" && typeof frame.userId === "number") this.someoneTyping(frame.channelId, frame.userId);
        break;
      case "quality": {
        const quality: VoiceState["quality"] = {};
        for (const entry of frame.members as (Quality & { id: number })[]) quality[entry.id] = { ping: entry.ping, loss: entry.loss };
        this.set({ quality });
        break;
      }
      case "emojis":
        this.set({ emojis: frame.emojis as CustomEmoji[] });
        break;
      case "files": {
        const channelId = String(frame.channelId);
        this.logEvent("files", "folder", `Files changed in ${this.channelName(channelId)}`);
        this.set({ filesChanged: { ...this.state.filesChanged, [channelId]: (this.state.filesChanged[channelId] ?? 0) + 1 } });
        break;
      }
      case "presence": {
        const members = frame.members as Member[];
        const mine = members.find((member) => member.id === this.state.me?.id);
        // People arriving in or leaving the channel this person stays in.
        const here = this.state.channelId;
        if (here && mine?.channelId === here) {
          const inside = (list: Member[]) => new Set(list.filter((member) => member.channelId === here && member.id !== mine.id).map((member) => member.id));
          const before = inside(this.state.members);
          const after = inside(members);
          if ([...after].some((id) => !before.has(id))) playSound("user_joined");
          else if ([...before].some((id) => !after.has(id))) playSound("user_left");
        }
        this.logPresence(this.state.members, members);
        if (!mine?.channelId) this.keys.forgetVoice();
        this.set({ members, channelId: mine?.channelId ?? null });
        break;
      }
      case "me": {
        const me = frame.me as Me;
        if (me.serverMuted && !this.state.me?.serverMuted) playSound("server_muted");
        this.set({ me });
        void this.media.setMayTalk(!me.serverMuted);
        break;
      }
      case "message": {
        const message = frame.message as TextMessage;
        this.stoppedTyping(message.channelId, message.author.id);
        this.inOrder(async () => this.addMessage(await this.openMessage(message)));
        break;
      }
      case "message.updated":
        this.inOrder(async () => this.updateMessage(await this.openMessage(frame.message as TextMessage)));
        break;
      case "devices":
        // Someone's device came (back): it may hold keys a waiting message needs.
        void this.keys.setDevices(frame.devices).then(() => {
          this.set({ myDevices: this.keys.ownDevices() });
          this.retryWaiting();
        });
        break;
      case "history":
        this.keys.setHistory(frame.history ?? null);
        break;
      case "e2ee.commit":
        void this.keys.commit(frame.commit as Commit).catch(() => undefined);
        break;
      case "e2ee.need":
        void this.keys.need(String(frame.channelId), String(frame.device), frame.epochs as number[]).catch(() => undefined);
        break;
      case "e2ee.rekey":
        void this.keys.rekey(String(frame.scope), String(frame.channelId), Number(frame.epoch), frame.devices as string[]).catch(() => undefined);
        break;
      case "moved": {
        const channelId = typeof frame.channelId === "string" ? frame.channelId : null;
        if (reason) this.onNotice(channelId ? "You were moved" : "You were removed from the channel", reason);
        this.logEvent("moves", "swap_horiz", channelId ? `You were moved to ${this.channelName(channelId)}${reason ? `: ${reason}` : ""}` : `You were removed from the channel${reason ? `: ${reason}` : ""}`);
        playSound("moved");
        if (channelId && typeof frame.token === "string") void this.startMedia(channelId, frame.token);
        else {
          this.set({ channelId: null });
          void this.media.leave();
        }
        break;
      }
      case "voice": {
        const service = frame.voice as VoiceService;
        const was = this.state.service;
        this.set({ service });
        if (service !== "running") {
          this.set({ channelId: null });
          void this.media.leave();
          if (was === "running") this.onNotice("Voice is offline", "This server's voice service stopped. Text chat still works.");
        }
        break;
      }
      case "server":
        this.set({ server: frame.server as VoiceState["server"] });
        break;
      case "kicked":
        playSound("kicked");
        this.end(reason ? `You were kicked: ${reason}` : "You were kicked from the server.");
        break;
      case "banned":
        this.end(reason ? `You were banned: ${reason}` : "You were banned from the server.");
        break;
      case "replaced":
        this.end("You connected to this server from somewhere else.");
        break;
      default:
        break;
    }
  }

  // Voice

  private async startMedia(channelId: string, token: string): Promise<void> {
    const tunnel = this.tunnel;
    const channel = this.state.channels.find((item) => item.id === channelId);
    if (!tunnel || !channel) return;
    if (!(await this.media.canEncrypt())) {
      // Moved here by an admin, on a system that can't encrypt voice: out again.
      this.request("channel.leave").catch(() => undefined);
      this.onNotice("Voice unavailable", NO_VOICE_ENCRYPTION);
      return;
    }
    if (channelId !== this.state.channelId) this.keys.forgetVoice();
    this.set({ channelId });
    await this.media.join({
      url: tunnel.ws,
      token,
      bitrate: channel.bitrate,
      muted: this.state.muted,
      deafened: this.state.deafened,
      mayTalk: !this.state.me?.serverMuted,
    });
  }

  async join(channelId: string): Promise<void> {
    if (channelId === this.state.channelId && this.state.media !== "failed" && this.state.media !== "off") return;
    if (!(await this.media.canEncrypt())) throw new VoiceError("unsupported", NO_VOICE_ENCRYPTION);
    const { token } = await this.request<{ token: string }>("channel.join", { channelId });
    if (this.state.channelId && this.state.channelId !== channelId) playSound("channel_switched");
    await this.startMedia(channelId, token);
  }

  async leave(): Promise<void> {
    this.set({ channelId: null });
    this.keys.forgetVoice();
    await Promise.all([this.media.leave(), this.request("channel.leave").catch(() => undefined)]);
  }

  /** Tells the server what to show beside this person's name. */
  private report(): void {
    void this.request("voice.state", { muted: this.state.muted, deafened: this.state.deafened, away: this.state.away, awayMessage: this.state.awayMessage }).catch(() => undefined);
    const prefs = loadVoicePrefs();
    if (prefs.rememberMute && !this.beforeAway && (prefs.muted !== this.state.muted || prefs.deafened !== this.state.deafened)) {
      saveVoicePrefs({ ...prefs, muted: this.state.muted, deafened: this.state.deafened });
    }
  }

  setMuted(muted: boolean): void {
    // Unmuting while deafened would talk into a channel you cannot hear.
    const deafened = muted ? this.state.deafened : false;
    if (muted !== this.state.muted) playSound(muted ? "mic_muted" : "mic_unmuted");
    else if (deafened !== this.state.deafened) playSound("sound_unmuted");
    this.set({ muted, deafened });
    void this.media.setDeafened(deafened).then(() => this.media.setMuted(muted));
    this.report();
  }

  setDeafened(deafened: boolean): void {
    if (deafened !== this.state.deafened) playSound(deafened ? "sound_muted" : "sound_unmuted");
    this.set({ deafened });
    void this.media.setDeafened(deafened);
    this.report();
  }

  async setSharing(on: boolean): Promise<void> {
    await this.media.setSharing(on);
  }

  /** Silences or restores the sound of one person's screen share, for this person only. */
  setStreamMuted(userId: number, muted: boolean): void {
    this.media.setStreamMuted(userId, muted);
  }

  // Text

  private patchText(channelId: string, change: (text: ChannelText) => ChannelText): void {
    const current = this.state.text[channelId] ?? EMPTY_TEXT;
    this.set({ text: { ...this.state.text, [channelId]: change(current) } });
  }

  /** Runs text events one after another, each after its text is opened. */
  private inOrder(work: () => Promise<void>): void {
    this.textQueue = this.textQueue.then(work).catch(() => undefined);
  }

  /** A message with its sealed text, and that of what it answers, opened. */
  private async openMessage(message: TextMessage): Promise<TextMessage> {
    const plain = message.deleted ? undefined : await this.keys.open(message.channelId, message.id, message.author.id, message.sealed ?? null);
    let replyTo = message.replyTo;
    if (replyTo && !replyTo.deleted) {
      replyTo = { ...replyTo, plain: await this.keys.open(message.channelId, replyTo.id, replyTo.author.id, replyTo.sealed ?? null) };
    }
    return { ...message, plain, replyTo };
  }

  private addMessage(message: TextMessage): void {
    const current = this.state.text[message.channelId];
    // History not loaded yet will include this message when it is.
    if (current?.loaded && !current.messages.some((item) => item.id === message.id)) {
      this.patchText(message.channelId, (text) => ({ ...text, messages: [...text.messages, message] }));
    }
    const seen = this.viewing === message.channelId && document.hasFocus();
    if (message.author.id !== this.state.me?.id && message.channelId === this.state.channelId) playSound("message");
    if (!seen && message.author.id !== this.state.me?.id) {
      this.set({ unread: { ...this.state.unread, [message.channelId]: (this.state.unread[message.channelId] ?? 0) + 1 } });
    }
  }

  /** A message was edited, deleted or reacted to: it and the replies quoting it change. */
  private updateMessage(message: TextMessage): void {
    const reply: Reply = {
      id: message.id,
      author: { id: message.author.id, username: message.author.username },
      body: message.body.slice(0, 160),
      sealed: message.deleted ? null : message.sealed,
      plain: message.plain,
      deleted: message.deleted,
      attachments: message.deleted ? 0 : message.attachments.length,
    };
    this.patchText(message.channelId, (text) => ({
      ...text,
      messages: text.messages.map((item) => (item.id === message.id ? message : item.replyTo?.id === message.id ? { ...item, replyTo: reply } : item)),
    }));
  }

  /** Text keys for a channel arrived: messages there that waited for one open now. */
  private keysArrived(channelId: string): void {
    window.clearTimeout(this.reopenTimers.get(channelId));
    // Keys often come several at once; open once they have.
    this.reopenTimers.set(channelId, window.setTimeout(() => {
      this.reopenTimers.delete(channelId);
      this.set({ keysTick: this.state.keysTick + 1 });
      const waiting = (plain?: OpenedText) => plain?.status === "waiting";
      if (!this.state.text[channelId]?.messages.some((item) => waiting(item.plain) || waiting(item.replyTo?.plain))) return;
      this.inOrder(async () => {
        const messages = this.state.text[channelId]?.messages ?? [];
        const opened = new Map<number, TextMessage>();
        for (const item of messages) {
          if (waiting(item.plain) || waiting(item.replyTo?.plain)) opened.set(item.id, await this.openMessage(item));
        }
        this.patchText(channelId, (text) => ({ ...text, messages: text.messages.map((item) => opened.get(item.id) ?? item) }));
      });
    }, 30));
  }

  /** Asks again for the keys of loaded channels with messages that wait for one. */
  private retryWaiting(): void {
    const waiting = (plain?: OpenedText) => plain?.status === "waiting";
    for (const [channelId, text] of Object.entries(this.state.text)) {
      if (text.messages.some((item) => waiting(item.plain) || waiting(item.replyTo?.plain))) this.keys.sync(channelId, true).catch(() => undefined);
    }
  }

  /** Marks a channel's text as on screen (or nothing, with null). */
  view(channelId: string | null): void {
    this.viewing = channelId;
    if (channelId && this.state.unread[channelId]) {
      const { [channelId]: _read, ...unread } = this.state.unread;
      this.set({ unread });
    }
  }

  /** Loads the newest page of a channel's text, or an earlier one. */
  async loadText(channelId: string, earlier = false): Promise<void> {
    const current = this.state.text[channelId] ?? EMPTY_TEXT;
    if (current.loading || (current.loaded && !earlier) || (earlier && !current.hasMore)) return;
    this.patchText(channelId, (text) => ({ ...text, loading: true }));
    try {
      // The channel's keys first, so the page opens as it arrives.
      await this.keys.sync(channelId).catch(() => undefined);
      const before = earlier ? current.messages[0]?.id : undefined;
      const page = await this.request<{ messages: TextMessage[]; hasMore: boolean }>("text.history", { channelId, before });
      const messages: TextMessage[] = [];
      for (const message of page.messages) messages.push(await this.openMessage(message));
      this.patchText(channelId, (text) => {
        const known = new Set(messages.map((message) => message.id));
        return {
          messages: [...messages, ...text.messages.filter((message) => !known.has(message.id))].sort((a, b) => a.id - b.id),
          hasMore: page.hasMore,
          loaded: true,
          loading: false,
        };
      });
    } catch (failure) {
      this.patchText(channelId, (text) => ({ ...text, loading: false }));
      throw failure;
    }
  }

  /** Sends a message, sealed: the server never gets its text, nor its attachments' keys. */
  async sendText(channelId: string, body: string, attachments: SealedAttachment[] = [], replyTo: number | null = null): Promise<void> {
    const sealed = await this.keys.seal(channelId, body, attachments);
    const { message } = await this.request<{ message: TextMessage }>("text.send", { channelId, sealed, attachmentIds: attachments.map((item) => item.id), replyTo });
    this.typedAt = 0;
    const opened = await this.openMessage(message);
    this.inOrder(async () => this.addMessage(opened));
  }

  /** Where a server emoji is shown from. It carries the session, so it is not for sharing. */
  mediaUrl(kind: "emojis", id: string): string {
    return `${this.tunnel?.http ?? ""}/api/${kind}/${encodeURIComponent(id)}?token=${encodeURIComponent(this.token)}`;
  }

  /** Fetches something from the server with the session in a header, not the address. */
  private async download(path: string): Promise<Uint8Array<ArrayBuffer>> {
    const tunnel = this.tunnel;
    if (!tunnel || !this.token) throw new VoiceError("disconnected", "You are not connected to the server.");
    let response: Response;
    try {
      response = await fetch(`${tunnel.http}${path}`, { headers: { Authorization: `Bearer ${this.token}` }, credentials: "omit", cache: "no-store" });
    } catch {
      throw new VoiceError("unreachable", "Could not reach the server.");
    }
    if (!response.ok) {
      const data = await response.json().catch(() => undefined);
      throw new VoiceError(data?.error ?? "server_error", data?.message ?? `The server returned an error (${response.status}).`);
    }
    return new Uint8Array(await response.arrayBuffer());
  }

  /**
   * A blob: URL of an attachment, decrypted here. Release it when it is off
   * screen; the last few stay decrypted for a while.
   */
  acquireMedia(item: MediaItem): Promise<string> {
    let entry = this.blobs.get(item.id);
    if (entry) {
      // Most recently used goes last.
      this.blobs.delete(item.id);
    } else {
      const made: { url?: string; promise: Promise<string>; refs: number } = { promise: Promise.resolve(""), refs: 0 };
      made.promise = (async () => {
        const bytes = await this.download(`/api/attachments/${encodeURIComponent(item.id)}`);
        const plain = item.key && item.iv ? await decryptFile(bytes, item.key, item.iv) : bytes;
        const url = URL.createObjectURL(new Blob([plain], { type: blobType(item) }));
        if (this.blobs.get(item.id) === made) made.url = url;
        else URL.revokeObjectURL(url);
        return url;
      })();
      made.promise.catch(() => {
        if (this.blobs.get(item.id) === made) this.blobs.delete(item.id);
      });
      entry = made;
    }
    entry.refs += 1;
    this.blobs.set(item.id, entry);
    return entry.promise;
  }

  releaseMedia(id: string): void {
    const entry = this.blobs.get(id);
    if (entry) entry.refs = Math.max(0, entry.refs - 1);
    let extra = this.blobs.size - BLOBS_KEPT;
    for (const [key, item] of this.blobs) {
      if (extra <= 0) break;
      if (item.refs > 0 || !item.url) continue;
      URL.revokeObjectURL(item.url);
      this.blobs.delete(key);
      extra -= 1;
    }
  }

  /** Sends bytes to the server with upload progress. */
  private upload<T>(path: string, body: Uint8Array<ArrayBuffer>, headers: Record<string, string>, onProgress: (done: number) => void, signal?: AbortSignal): Promise<T> {
    const tunnel = this.tunnel;
    if (!tunnel || this.state.phase !== "connected") return Promise.reject(new VoiceError("disconnected", "You are not connected to the server."));
    return new Promise((resolve, reject) => {
      // XMLHttpRequest, for upload progress.
      const upload = new XMLHttpRequest();
      upload.open("POST", `${tunnel.http}${path}`);
      upload.responseType = "json";
      upload.setRequestHeader("Authorization", `Bearer ${this.token}`);
      upload.setRequestHeader("Content-Type", "application/octet-stream");
      for (const [name, value] of Object.entries(headers)) upload.setRequestHeader(name, value);
      upload.upload.onprogress = (event) => onProgress(event.lengthComputable ? event.loaded / event.total : 0);
      upload.onload = () => {
        const reply = upload.response as (T & { ok?: boolean; error?: string; message?: string }) | null;
        if (upload.status === 200 && reply?.ok) resolve(reply);
        else reject(new VoiceError(reply?.error ?? "server_error", reply?.message ?? "The server did not take the file."));
      };
      upload.onerror = () => reject(new VoiceError("unreachable", "The upload was interrupted."));
      upload.onabort = () => reject(new VoiceError("cancelled", "Upload cancelled."));
      if (signal?.aborted) return upload.abort();
      signal?.addEventListener("abort", () => upload.abort());
      upload.send(body);
    });
  }

  /**
   * Encrypts an image, video or sound and uploads it for a message about to
   * be sent. Its key, real name and type go in the sealed message. `onProgress` gets 0 to 1.
   */
  async uploadAttachment(channelId: string, file: File, onProgress: (done: number) => void, signal?: AbortSignal): Promise<SealedAttachment> {
    if (!this.tunnel || this.state.phase !== "connected") throw new VoiceError("disconnected", "You are not connected to the server.");
    // Windows leaves the type empty for some files.
    const type = file.type || EXTENSION_TYPES[file.name.split(".").pop()?.toLowerCase() ?? ""] || "";
    const kind = type.split("/")[0] as Attachment["kind"];
    const limit = this.state.attachmentLimits[kind];
    if (!["image", "video", "audio"].includes(kind)) throw new VoiceError("invalid", `${file.name} is not an image, video or sound.`);
    if (!limit) throw new VoiceError("files_off", `This server does not take ${kind === "audio" ? "sound" : kind} uploads.`);
    if (file.size + TAG_BYTES > limit) throw new VoiceError("too_large", `${file.name} is too large. ${kind === "audio" ? "Sounds" : kind === "image" ? "Images" : "Videos"} can be up to ${Math.floor(limit / 1048576)} MB here.`);
    const bytes = new Uint8Array(await file.arrayBuffer());
    // The server can't look inside an encrypted file, so the check is made here.
    if (!looksLike(type, bytes)) throw new VoiceError("invalid", "That file is not the kind it says it is.");
    const { ciphertext, key, iv } = await encryptFile(bytes);
    const query = new URLSearchParams({ channel: channelId, kind });
    const { attachment } = await this.upload<{ attachment: Attachment }>(`/api/attachments?${query}`, ciphertext, {}, onProgress, signal);
    return { id: attachment.id, key: b64(key), iv: b64(iv), name: file.name, type, kind, size: file.size };
  }

  /** Replaces a message's text, sealed again with the same uid and attachments. */
  async editText(message: TextMessage, body: string): Promise<void> {
    if (message.plain?.status !== "ok" && message.plain?.status !== "plain") throw new VoiceError("invalid", "This message can't be decrypted, so it can't be edited.");
    const opened = message.plain.status === "ok" ? message.plain : undefined;
    const sealed = await this.keys.seal(message.channelId, body, opened?.attachments ?? [], opened?.uid);
    await this.request("text.edit", { messageId: message.id, sealed });
  }

  /** Adds or takes back this person's reaction, showing it at once. */
  async react(message: TextMessage, emoji: string, on: boolean): Promise<void> {
    const me = this.state.me?.id;
    if (me === undefined) return;
    const apply = (adding: boolean) => this.patchText(message.channelId, (text) => ({
      ...text,
      messages: text.messages.map((item) => {
        if (item.id !== message.id) return item;
        const others = item.reactions.map((reaction) => (reaction.emoji === emoji ? { ...reaction, userIds: reaction.userIds.filter((id) => id !== me) } : reaction));
        const reactions = adding
          ? (others.some((reaction) => reaction.emoji === emoji)
            ? others.map((reaction) => (reaction.emoji === emoji ? { ...reaction, userIds: [...reaction.userIds, me] } : reaction))
            : [...others, { emoji, userIds: [me] }])
          : others;
        return { ...item, reactions: reactions.filter((reaction) => reaction.userIds.length > 0) };
      }),
    }));
    apply(on);
    try {
      await this.request(on ? "reaction.add" : "reaction.remove", { messageId: message.id, emoji });
    } catch (failure) {
      apply(!on);
      throw failure;
    }
  }

  deleteText(messageId: number): Promise<unknown> {
    return this.request("text.delete", { messageId });
  }

  // Admin and roles. The server checks every one of these.

  redeemKey(key: string): Promise<unknown> {
    return this.request("key.redeem", { key });
  }

  createChannel(input: Pick<Channel, "name" | "kind" | "topic"> & Partial<Pick<Channel, "bitrate" | "screenshare">>): Promise<{ channel: Channel }> {
    return this.request("channel.create", input);
  }

  updateChannel(channelId: string, change: Partial<Pick<Channel, "name" | "topic" | "bitrate" | "screenshare">> & { isDefault?: true }): Promise<unknown> {
    return this.request("channel.update", { channelId, ...change });
  }

  deleteChannel(channelId: string): Promise<unknown> {
    return this.request("channel.delete", { channelId });
  }

  reorderChannels(ids: string[]): Promise<unknown> {
    return this.request("channel.reorder", { ids });
  }

  kick(userId: number, reason: string): Promise<unknown> {
    return this.request("member.kick", { userId, reason });
  }

  ban(userId: number, reason: string): Promise<unknown> {
    return this.request("member.ban", { userId, reason });
  }

  move(userId: number, channelId: string | null): Promise<unknown> {
    return this.request("member.move", { userId, channelId });
  }

  serverMute(userId: number, muted: boolean): Promise<unknown> {
    return this.request("member.mute", { userId, muted });
  }

  setAdmin(userId: number, admin: boolean): Promise<unknown> {
    return this.request("member.admin", { userId, admin });
  }

  // Client info

  memberInfo(userId: number): Promise<MemberInfo> {
    return this.request<{ info: MemberInfo }>("member.info", { userId }).then((reply) => reply.info);
  }

  /**
   * Tells the server how this app's media connection is doing, every few
   * seconds while in a channel, so anyone's client info can show it.
   */
  private async reportStats(): Promise<void> {
    const counters = await this.media.counters();
    if (!counters) {
      this.lastCounters = undefined;
      return;
    }
    const now = performance.now();
    const last = this.lastCounters;
    this.lastCounters = { at: now, counters };
    // Totals that went down mean a new media connection: start again.
    if (!last || counters.bytesSent < last.counters.bytesSent || counters.bytesReceived < last.counters.bytesReceived) return;
    const seconds = (now - last.at) / 1000;
    if (seconds <= 0) return;
    const lossOf = (lost: number, passed: number) => (lost + passed > 0 ? Math.max(0, (lost / (lost + passed)) * 100) : 0);
    const sent = counters.packetsSent - last.counters.packetsSent;
    const lostSent = counters.lostSent - last.counters.lostSent;
    this.request("stats.report", {
      bytesSent: counters.bytesSent,
      bytesReceived: counters.bytesReceived,
      rateSent: (counters.bytesSent - last.counters.bytesSent) / seconds,
      rateReceived: (counters.bytesReceived - last.counters.bytesReceived) / seconds,
      lossSent: sent > 0 ? Math.min(100, Math.max(0, (lostSent / sent) * 100)) : 0,
      lossReceived: lossOf(counters.lostReceived - last.counters.lostReceived, counters.packetsReceived - last.counters.packetsReceived),
      voiceBitrate: counters.voiceBitrate,
    }).catch(() => undefined);
  }

  // Channel files

  /** A channel's files, newest first, with each one's sealed record opened. */
  async listFiles(channelId: string): Promise<ChannelFile[]> {
    const reply = await this.request<{ files: ChannelFile[]; limit: FileLimit }>("files.list", { channelId });
    if (reply.limit.maxBytes !== this.state.fileLimit.maxBytes || reply.limit.enabled !== this.state.fileLimit.enabled) this.set({ fileLimit: reply.limit });
    return Promise.all(reply.files.map(async (file) => ({ ...file, opened: await this.keys.openFile(channelId, file.uploader.id, file.meta ?? null) })));
  }

  deleteFile(fileId: string): Promise<unknown> {
    return this.request("file.delete", { fileId });
  }

  /** Downloads a file, decrypts it here and saves it under its real name. */
  async saveFile(file: ChannelFile): Promise<void> {
    const opened = file.opened;
    if (file.meta && opened?.status !== "ok") throw new VoiceError("invalid", "This file can't be decrypted yet.");
    const bytes = await this.download(`/api/files/${encodeURIComponent(file.id)}`);
    const plain = opened?.status === "ok" ? await decryptFile(bytes, opened.key, opened.iv) : bytes;
    const name = opened?.status === "ok" ? opened.name : file.name;
    const url = URL.createObjectURL(new Blob([plain], { type: "application/octet-stream" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = name.replace(/[\\/:*?"<>|\u0000-\u001f]/g, "_") || "file";
    link.hidden = true;
    document.body.append(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
  }

  /** Encrypts a file and uploads it to a channel, its name and key sealed beside it. `onProgress` is called with 0 to 1. `signal` cancels. */
  async uploadFile(channelId: string, file: File, onProgress: (done: number) => void, signal?: AbortSignal): Promise<ChannelFile> {
    if (!this.tunnel || this.state.phase !== "connected") throw new VoiceError("disconnected", "You are not connected to the server.");
    const limit = this.state.fileLimit;
    if (!limit.enabled) throw new VoiceError("files_off", "File transfer is switched off on this server.");
    if (file.size === 0) throw new VoiceError("invalid", `${file.name} is empty.`);
    if (file.size + TAG_BYTES > limit.maxBytes) {
      throw new VoiceError("too_large", `${file.name} is too large. Files can be up to ${Math.floor(limit.maxBytes / 1048576)} MB on this server.`);
    }
    const { ciphertext, key, iv } = await encryptFile(new Uint8Array(await file.arrayBuffer()));
    const meta = await this.keys.sealFile(channelId, { name: file.name.slice(0, 255), type: file.type || "application/octet-stream", key: b64(key), iv: b64(iv) });
    const query = new URLSearchParams({ channel: channelId });
    const reply = await this.upload<{ file: ChannelFile }>(`/api/files?${query}`, ciphertext, { "X-Invid-Meta": b64(utf8(JSON.stringify(meta))) }, onProgress, signal);
    return reply.file;
  }

  /** A person's security code, from their pinned devices (or this person's own). */
  securityCode(userId: number): Promise<string | null> {
    return this.keys.securityCode(userId);
  }

  /** Removes one of this person's other devices from the server: it gets no later keys. */
  removeDevice(deviceId: string): Promise<unknown> {
    return this.request("device.remove", { deviceId });
  }

  /** This person has seen that someone's keys changed. */
  acknowledgeKeys(userId: number): void {
    if (this.state.keysChanged.includes(userId)) this.set({ keysChanged: this.state.keysChanged.filter((id) => id !== userId) });
  }

  dismissNotice(): void {
    this.set({ notice: "" });
  }
}

/** The client's state, re-rendering the component when it changes. */
export function useVoice(client: VoiceClient): VoiceState {
  const [state, setState] = useState(client.state);
  useEffect(() => {
    setState(client.state);
    return client.subscribe(() => setState(client.state));
  }, [client]);
  return state;
}

export const serverLabel = (state: VoiceState) => state.server?.name ?? (state.address ? addressOf(state.address) : "Voice server");
