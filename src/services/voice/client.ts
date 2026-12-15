// The app's connection to one self-hosted voice server. Screens read `state`
// through `useVoice` and call the methods here; the work is done by:
//
//   state.ts          the state screens see, and useVoice
//   connection.ts     tunnel, session, QUIC requests, attempts, noticing a dead connection
//   reconnect.ts      counting and timing reconnect attempts
//   events.ts         the server's events applied to the state
//   text.ts           channel text: history, live messages, edits, reactions
//   transfers.ts      attachments and channel files, encrypted here
//   away.ts           away, auto-away, activity and typing
//   serverLog.ts      the server log
//   hotkeyActions.ts  what hotkeys do, and keeping them bound
//   stats.ts          media figures for client info
//   keys.ts, media.ts end-to-end keys, and the channel's voice and screen shares

import { NativeText } from "./nativeText";
import { showWindow } from "../../app/native";
import type { Session } from "../api/auth";
import { Away, Typing } from "./away";
import { reconcile, type PublicBookmark } from "./sync";
import { bookmarkAccount, bookmarkSync, findBookmark, loadBookmarks, replaceBookmarks, saveBookmark, type Bookmark } from "./bookmarks";
import { loadResume, saveResume, startupTarget } from "./resume";
import { resetDeviceKeys } from "./deviceReset";
import { recordDiagnostic } from "../diagnostics";
import { retryable, ServerConnection, type Attempt, type Frame } from "./connection";
import { applyEvent, list, strings, type EventHost } from "./events";
import { HotkeyActions } from "./hotkeyActions";
import { KeyManager } from "./keys";
import { Media, type ShareChoice, type ShareInfo } from "./media";
import { Pokes } from "./pokes";
import { loadVoicePrefs, onVoicePrefs, saveVoicePrefs } from "./prefs";
import { ServerLog } from "./serverLog";
import { Retries, type RetryStatus } from "./reconnect";
import { playSound } from "./sounds";
import { hasFeature, IDLE, StateStore, type Ended, type VoiceState } from "./state";
import { StatsReporter } from "./stats";
import { can, canServer, memberCanView, safeRole, sendBlockReason } from "./permissions";
import { setJumpHandler } from "./incoming";
import { Search } from "./search";
import { TextChannels } from "./text";
import { Threads, type ThreadChange } from "./threads";
import { Transfers } from "./transfers";
import { cleanKnownMember } from "./userList";
import {
  PasswordNeeded,
  TrustNeeded,
  VoiceError,
  type Category,
  type Channel,
  type ChannelFile,
  type CustomEmoji,
  type FileLimit,
  type KnownMember,
  type Me,
  type Member,
  type MemberInfo,
  type MediaItem,
  type Ban,
  type Override,
  type Role,
  type SealedAttachment,
  type ServerInfo,
  type TextMessage,
  type Thread,
  type VoiceService,
} from "./types";

/** At most this many `member.list` pages are asked for (the server sends up to 1000 people a page). */
const MEMBER_PAGES_MAX = 100;

/** hello.overrides (a flat list) by channel. */
function groupOverrides(value: unknown): Record<string, Override[]> {
  const grouped: Record<string, Override[]> = {};
  for (const override of Array.isArray(value) ? (value as Override[]) : []) (grouped[override.channelId] ??= []).push(override);
  return grouped;
}

/** hello.reads as a record by channel. */
function readMarkers(value: unknown): VoiceState["reads"] {
  const reads: VoiceState["reads"] = {};
  for (const item of Array.isArray(value) ? (value as { channelId: string; lastReadId: number; mentions: number }[]) : []) {
    reads[item.channelId] = { lastReadId: Number(item.lastReadId) || 0, mentions: Number(item.mentions) || 0 };
  }
  return reads;
}

/** How a reconnect refused for a reason that asking again won't change is shown. */
function refusal(failure: unknown): Omit<Ended, "server"> {
  if (failure instanceof TrustNeeded) return { kind: "certificate", message: "", fingerprint: failure.fingerprint };
  if (failure instanceof PasswordNeeded) return { kind: "password", message: "", wrong: failure.wrong };
  if (failure instanceof VoiceError && failure.code === "banned") return { kind: "banned", message: failure.message };
  return {
    kind: "gave_up",
    message: failure instanceof Error && failure.message ? failure.message : "The server refused the connection.",
    ...(failure instanceof VoiceError && { code: failure.code }),
  };
}

/** An end as a sentence, for the connect dialog that was waiting when it came, or a toast outside Voice mode. */
export function endSentence({ kind, message }: Pick<Ended, "kind" | "message">): string {
  if (kind === "kicked") return message ? `You were kicked: ${message}` : "You were kicked from the server.";
  if (kind === "banned") return message ? `You were banned: ${message}` : "You were banned from the server.";
  if (kind === "replaced") return "This device connected to the server again from another window, so this one was disconnected.";
  if (kind === "certificate") return "The server's certificate changed. Open Voice to check it and connect again.";
  if (kind === "password") return "The server's password changed. Open Voice to enter the new one.";
  return message || "The connection to the server was lost.";
}

/** How long a `closing` from the server is kept waiting for the loss it announced. */
const RESTARTING_FORGET_MS = 30_000;

export { hasFeature, serverLabel, useVoice, type ChannelText, type LogEntry, type LogKind, type VoiceState } from "./state";

export class VoiceClient {
  private readonly store = new StateStore();
  private readonly connection: ServerConnection;
  private readonly media: Media;
  private readonly keys: KeyManager;
  private readonly log: ServerLog;
  private readonly text: TextChannels;
  private readonly threads: Threads;
  /** Searching the server's text (search.ts); screens watch `search.status`. */
  readonly search: Search;
  private readonly transfers: Transfers;
  private readonly away: Away;
  private readonly typingNotes: Typing;
  private readonly pokes: Pokes;
  private readonly stats: StatsReporter;
  private readonly hotkeys: HotkeyActions;
  private readonly events: EventHost;
  private nativeText?: NativeText;
  private voiceGeneration?: string;
  private voiceRoster?: unknown;
  /** What to reconnect to, retained for "Try again". */
  private target?: { bookmark: Bookmark; password?: string };
  /** Counts and times the attempts while reconnecting. */
  private readonly retries: Retries;
  /** The voice channel to go back to once reconnected, from when the connection was lost. */
  private rejoin: { id: string; name: string } | null = null;
  /** What the server said as it closed (`closing`), for the loss that follows; null when it said nothing. */
  private restarting: string | null = null;
  /** The server as it was when reconnecting gave up, named again by "Try again". */
  private lastServer?: VoiceState["server"];
  private readonly wentOffline = () => this.retries.setOffline(true);
  private readonly cameOnline = () => this.retries.setOffline(false);
  /** The attempt of the `connect` call in progress, if any. */
  private connecting?: Attempt;
  /** A connect the server ended on purpose (too many devices), and why. */
  private endedConnect?: { attempt: Attempt; error: VoiceError };
  /** Stops taking up saved settings; set while connected. */
  private stopPrefs?: () => void;
  /** The `member.list` request in flight, shared by everyone asking meanwhile. */
  private listingMembers: Promise<KnownMember[]> | null = null;
  /** `member.known` and `member.forgotten` that came while `member.list` was being fetched, applied over its answer. */
  private knownChanges: ((known: KnownMember[]) => KnownMember[])[] | null = null;
  /** Forgets a `closing` that no lost connection followed. */
  private restartingTimer?: number;
  /** The channel whose text is on screen (`view`), or null. */
  viewing: string | null = null;
  /** The server ID from this connection's `info`, bound into voice and text group IDs. */
  private nativeServerId?: string;
  /** Called with a short notice the shell shows as a toast. */
  onNotice: (title: string, message: string) => void = () => undefined;

  private bookmarkTimer?: number;
  private syncing = false;
  /** The conflict last told to the person, so each is said once. */
  private syncNotice = "";
  private readonly syncChanged = () => void this.syncSaved();

  /**
   * Brings this account's saved servers in line with its other devices, once
   * the person has turned that on. Only names and addresses are sent: trust,
   * passwords and "connect on startup" stay here. A server changed on two
   * devices is left alone and said, never overwritten.
   */
  private async syncSaved(): Promise<void> {
    if (this.syncing || !navigator.onLine || bookmarkSync() !== true) return;
    this.syncing = true;
    try {
      const id = this.session.user.id;
      const key = `invid.voice.synced.${id}`;
      const before = loadBookmarks();
      const identified = before.filter((bookmark): bookmark is Bookmark & PublicBookmark => !!bookmark.serverId);
      const synced = await reconcile(identified, JSON.parse(localStorage.getItem(key) || "[]") as PublicBookmark[],
        (path, body, method) => this.session.request(path, { body, method }));
      // Disposed, or the list changed while the site was asked: the next round settles it.
      if (this.bookmarkTimer === undefined || JSON.stringify(before) !== JSON.stringify(loadBookmarks())) return;
      // A server from another device arrives without trust: its certificate is asked about on the first connect.
      const next = [...synced.map(({ revision: _, ...bookmark }) => bookmark), ...before.filter((bookmark) => !bookmark.serverId)];
      if (JSON.stringify(before) !== JSON.stringify(next)) replaceBookmarks(id, next);
      localStorage.setItem(key, JSON.stringify(synced.map(({ serverId, name, host, port, revision }) => ({ serverId, name, host, port, revision }))));
      this.syncNotice = "";
    } catch (failure) {
      // Older sites and dropped connections keep the local list; a conflict is the person's to settle.
      const message = failure instanceof Error ? failure.message : "";
      if (message.startsWith("Bookmark conflict") && message !== this.syncNotice) {
        this.syncNotice = message;
        this.onNotice("Saved servers not synced", "A saved server was changed on this computer and on another device. Remove it on one of them, then add it again.");
      }
    } finally {
      this.syncing = false;
    }
  }

  constructor(private readonly session: Session) {
    bookmarkAccount(session.user.id);
    this.bookmarkTimer = window.setInterval(this.syncChanged, 60000);
    window.addEventListener("invid-bookmark-sync", this.syncChanged);
    void this.syncSaved();
    const store = this.store;
    const request = <T extends Frame = Frame>(op: string, data: Frame = {}) => this.connection.request<T>(op, data);
    this.connection = new ServerConnection({
      event: (frame) => {
        const native = this.connection.native;
        if (native && (String(frame.event).startsWith("text.") || ["message", "message.updated"].includes(String(frame.event)))) {
          if (!this.nativeText) return;
          this.nativeText.handle(frame, () => {
            if (this.connection.native === native) applyEvent(this.events, frame);
          }, () => {
            if (this.connection.native === native) this.onNotice("Encrypted text unavailable", "A text group or message could not be verified.");
          });
        } else if (native && frame.event === "voice.roster") {
          const { roster, generation, channelId } = frame;
          this.voiceRoster = roster;
          this.voiceGeneration = String(generation);
          void this.keys.approveRoster(roster).then((identity) => {
            if (this.connection.native === native && generation === this.voiceGeneration) native.local({
              op: "local.roster", server: this.nativeServerId, channelId, generation, roster, ...identity,
            });
          }).catch(() => {
            if (this.connection.native !== native || generation !== this.voiceGeneration) return;
            void this.leave();
            this.onNotice("Voice unavailable", "A voice device could not be verified.");
          });
        } else if (native && String(frame.event).startsWith("native.")) {
          this.media.nativeEvent(frame);
        } else applyEvent(this.events, frame);
      },
      lost: () => this.lost(),
    });
    this.retries = new Retries({ attempt: () => void this.reconnect(), changed: (status) => this.showReconnect(status) });
    window.addEventListener("offline", this.wentOffline);
    window.addEventListener("online", this.cameOnline);
    this.log = new ServerLog(store);
    this.media = new Media({
      status: (media, detail) => this.set({ media, mediaError: media === "failed" ? detail ?? "" : "" }),
      speaking: (speaking, localSpeaking) => {
        this.set({ speaking, localSpeaking });
        this.away.speaking();
      },
      shares: (shares) => {
        if (shares.length > this.state.shares.length) playSound("share_started");
        this.set({ shares });
      },
      share: (share, ended) => {
        this.set({ share });
        if (ended) this.onNotice("Screen share ended", ended);
      },
      micUnavailable: (reason) => {
        this.set({ muted: true });
        this.media.setAudioState(true, this.state.deafened);
        this.report();
        this.onNotice("Microphone unavailable", reason);
      },
      secured: (voiceSecured) => this.set({ voiceSecured }),
    });
    store.subscribe((change) => {
      if ("me" in change || "members" in change || "channelPermissions" in change || "phase" in change || "channelId" in change) {
        this.media.setMayTalk(this.maySpeak());
      }
    });
    this.keys = new KeyManager({
      nativeText: () => this.connection.native ? this.nativeText : undefined,
      request: <T,>(op: string, data: Record<string, unknown>) => request(op, data) as unknown as Promise<T>,
      keysChanged: (ids) => {
        if (this.voiceRoster && !this.keys.trustsRoster(this.voiceRoster)) {
          void this.leave().catch(() => undefined);
        }
        for (const id of ids) {
          const member = this.state.members.find((item) => item.id === id);
          this.log.add("people", "warning", member ? "'s security keys changed. Check their security code." : "Someone's security keys changed. Check their security code.", member);
        }
        this.set({ keysChanged: [...new Set([...this.state.keysChanged, ...ids])] });
      },
      ownDevicesAdded: (count) => {
        for (let index = 0; index < count; index++) this.log.add("people", "warning", "A new device was added to your account on this server");
      },
      textKeys: (channelId) => this.text.keysArrived(channelId),
      historyChanged: (history) => this.set({ history }),
      // A thread's readers are its channel's.
      mayRead: (channelId, userId, strict) => memberCanView(this.state, this.state.threads[channelId]?.parentId ?? channelId, userId, strict),
    });
    this.typingNotes = new Typing(store, request);
    this.text = new TextChannels({
      store,
      keys: this.keys,
      request,
      sent: () => this.typingNotes.sent(),
      bypassesSlowmode: (channelId) => this.canIn(this.parentOf(channelId), "text.bypassSlowmode"),
    });
    this.threads = new Threads({ store, request, forget: (threadId) => this.text.forget(threadId) });
    this.pokes = new Pokes({ store, keys: this.keys, log: this.log, request });
    this.search = new Search({
      channels: () => this.state.channels.map((channel) => ({ id: channel.id, name: channel.name })),
      threads: (channelId, archived) => this.threads.list(channelId, archived),
      request,
      sync: (channelId) => this.keys.sync(channelId),
      open: (message) => this.keys.open(message.channelId, message.id, message.author.id, message.sealed ?? null),
      userName: (id) => this.state.members.find((member) => member.id === id)?.username ?? this.authorName(id),
      roleName: (id) => this.state.roles.find((role) => role.id === id)?.name,
    });
    // Notifications select the channel, then ask the text to show the message.
    setJumpHandler((channelId, messageId) => void this.jumpTo(channelId, messageId).catch(() => undefined));
    this.transfers = new Transfers({ store, connection: this.connection, keys: this.keys });
    this.away = new Away({
      store,
      request,
      setMuted: (muted) => this.setMuted(muted),
      setDeafened: (deafened) => this.setDeafened(deafened),
      report: () => this.report(),
    });
    this.stats = new StatsReporter({ counters: () => this.media.counters(), report: (figures) => request("stats.report", figures) });
    this.hotkeys = new HotkeyActions({
      store,
      media: this.media,
      setMuted: (muted) => this.setMuted(muted),
      setDeafened: (deafened) => this.setDeafened(deafened),
      stopShare: () => this.stopShare(),
      openShareMenu: () => this.openShareMenu(),
      setAway: (away, message) => this.setAway(away, message),
      disconnect: () => this.disconnect(),
      notice: (title, message) => this.onNotice(title, message),
    });
    const client = this; // for the host's getter
    this.events = {
      store,
      media: this.media,
      keys: this.keys,
      log: this.log,
      text: this.text,
      threads: this.threads,
      typing: this.typingNotes,
      pokes: this.pokes,
      notice: (title, message) => this.onNotice(title, message),
      end: (kind, message, code) => this.end({ kind, message }, code),
      closing: (message) => {
        this.restarting = message;
        // The server may say it is closing and then stay up: the next loss, much later, isn't a restart.
        clearTimeout(this.restartingTimer);
        this.restartingTimer = window.setTimeout(() => {
          if (this.state.phase === "connected") this.restarting = null;
        }, RESTARTING_FORGET_MS);
      },
      left: () => this.forgetTarget(),
      forgotten: new Set(),
      holdKnownChange: (change) => void this.knownChanges?.push(change),
      refreshKnown: () => void this.listMembers().catch(() => undefined),
      startMedia: (channelId) => this.startMedia(channelId),
      get joining(): boolean { return client.joins > 0; },
    };
  }

  get state(): VoiceState {
    return this.store.state;
  }

  subscribe(listener: (change: Partial<VoiceState>) => void): () => void {
    return this.store.subscribe(listener);
  }

  private set(change: Partial<VoiceState>): void {
    // Connection and media changes, for Copy diagnostics.
    if (change.phase && change.phase !== this.state.phase) recordDiagnostic("connection", `phase ${change.phase}`);
    if (change.media && change.media !== this.state.media) recordDiagnostic("connection", `media ${change.media}`);
    this.store.set(change);
    this.remember();
  }

  /** The resume point last written, so unchanged state writes nothing. */
  private remembered = "";
  /** Set while the connection is being taken down: what changes then is not remembered. */
  private closing = false;

  /**
   * While connected, remembers the server and voice channel, so the next
   * launch can go back to them (connectOnStartup). Only disconnect(), or the
   * server ending the connection, forgets them: quitting keeps them.
   */
  private remember(): void {
    const { phase, address, channelId, channels } = this.state;
    if (phase !== "connected" || !address || this.closing) return;
    const channelName = (channelId && channels.find((channel) => channel.id === channelId)?.name) || null;
    const point = { host: address.host, port: address.port, channelId: channelId ?? null, channelName };
    const key = JSON.stringify(point);
    if (key === this.remembered) return;
    this.remembered = key;
    saveResume(point);
  }

  /**
   * The voice channel another of this person's devices is in, or null. The
   * member list shows a person once, in the channel of their device in voice;
   * before this device joins, that can only be another device's.
   */
  private voiceOnOtherDevice(): string | null {
    const { me, members, channelId } = this.state;
    const theirs = members.find((member) => member.id === me?.id)?.channelId;
    return theirs && theirs !== channelId ? theirs : null;
  }

  private forgetResume(): void {
    this.remembered = "";
    saveResume(null);
  }

  private startupTried = false;
  /** channel.join requests of this device in flight (EventHost.joining). */
  private joins = 0;

  /**
   * Once per launch: connects back to the server, and rejoins the voice
   * channel, the person was in when the app closed; or else to the saved
   * server they chose to connect to on startup. A server that needs a
   * password is left for them to open, as passwords are never saved.
   */
  async connectOnStartup(): Promise<void> {
    if (this.startupTried) return;
    this.startupTried = true;
    const target = startupTarget(loadResume(), loadBookmarks());
    if (!target || this.state.phase !== "idle") return;
    const server = target.bookmark.name || target.bookmark.host;
    try {
      await this.connect(target.bookmark);
    } catch (failure) {
      if (failure instanceof PasswordNeeded) return;
      // Overtaken: the person connected somewhere else meanwhile.
      if (failure instanceof VoiceError && failure.code === "cancelled") return;
      const reason = failure instanceof Error && failure.message ? failure.message : "Open Voice to connect.";
      this.onNotice(`Couldn't reconnect to ${server}`, failure instanceof TrustNeeded ? "Its certificate changed. Open Voice to check it." : reason);
      return;
    }
    const { channelId, channelName } = target;
    if (!channelId || (this.state.phase as VoiceState["phase"]) !== "connected" || this.state.service !== "running") return;
    if (!this.state.channels.some((channel) => channel.id === channelId)) return;
    // Opening the app never takes voice from another device: the voice bar
    // offers "Take voice back" instead.
    if (this.state.voiceElsewhere) return;
    await this.join(channelId).catch((failure) => {
      const name = channelName ?? "your voice channel";
      if (failure instanceof VoiceError && failure.code === "full") this.onNotice("Not back in voice", `${name} is full, so you weren't put back in voice.`);
      else this.onNotice("Not back in voice", `Couldn't rejoin ${name}.`);
    });
  }

  /**
   * Recent media figures for Copy diagnostics and Developer statistics:
   * numbers only (a yes or no as 1 or 0), null before any arrive.
   */
  async mediaFigures(): Promise<Record<string, number> | null> {
    const counters = await this.media.counters().catch(() => null);
    if (!counters) return null;
    const { diagnostics, lostSent, lostReceived, packetsSent, packetsReceived, voiceBitrate } = counters;
    const figures: Record<string, number> = { packetsSent, packetsReceived, lostSent, lostReceived, voiceBitrate };
    for (const [key, value] of Object.entries(diagnostics ?? {})) {
      if (typeof value === "number" && Number.isFinite(value)) figures[key] = value;
      else if (typeof value === "boolean") figures[key] = value ? 1 : 0;
    }
    return figures;
  }

  /** What Copy diagnostics reports of this connection: no names, keys or tokens. */
  diagnostics(): { server: { host: string; port: number; protocol: number | null; features: string[] } | null; phase: string; media: string; native: string } {
    const { address, phase, media, features } = this.state;
    const native = this.connection.native;
    return {
      server: address ? { host: address.host, port: address.port, protocol: native ? 2 : null, features: [...features] } : null,
      phase,
      media: String(media),
      native: native ? (native.open ? "open" : "closed") : "none",
    };
  }

  get connected(): boolean {
    return this.state.phase === "connected";
  }

  /** Whether this person holds a server permission (`channel.manage`, `member.ban`, ...). */
  can(action: string): boolean {
    return canServer(this.state, action);
  }

  /** Whether this person holds a channel permission in a channel (`text.send`, `voice.connect`, ...). */
  canIn(channelId: string | null | undefined, key: string): boolean {
    return can(this.state, channelId, key);
  }

  /** Why this person can't post in a channel ("You're timed out until 21:40"), or null when they can. */
  sendBlockReason(channelId: string): string | null {
    return sendBlockReason(this.state, channelId);
  }

  // Connecting

  /**
   * Connects to a server. Rejects with TrustNeeded when its certificate has
   * to be confirmed (connect again with the fingerprint as `pin`) and with
   * PasswordNeeded when it wants a password. Rejects with code "cancelled"
   * when it is disconnected (or another connect starts) before it finishes.
   */
  async connect(bookmark: Bookmark, password?: string): Promise<void> {
    await this.disconnect();
    this.set({ ...IDLE, phase: "connecting", address: { host: bookmark.host, port: bookmark.port } });
    const attempt = this.connection.begin();
    this.connecting = attempt;
    try {
      await this.handshake(attempt, bookmark, password, false);
    } catch (failure) {
      // Only the connect still wanted cleans up: a cancel or a newer connect has taken over.
      if (this.endedConnect?.attempt === attempt) {
        const ended = this.endedConnect.error;
        this.endedConnect = undefined;
        throw ended;
      }
      if (this.connecting !== attempt) throw failure;
      recordDiagnostic("error", `connect failed: ${failure instanceof VoiceError ? failure.code : failure instanceof Error ? failure.name : "unknown"}`);
      this.connecting = undefined;
      this.teardown(true);
      this.set(IDLE);
      // Overtaken by nobody: the connection closed under it.
      if (failure instanceof VoiceError && failure.code === "cancelled") throw new VoiceError("unreachable", "The server closed the connection.");
      throw failure;
    }
    if (this.connecting === attempt) this.connecting = undefined;
  }

  /**
   * Makes the connection, then this computer's device for the server. The
   * server's `hello` is applied as soon as it comes, so events that arrive
   * while the keys are set up change it rather than being overwritten.
   */
  private async handshake(attempt: Attempt, bookmark: Bookmark, password: string | undefined, reconnect: boolean): Promise<void> {
    let nativeBundle: Awaited<ReturnType<typeof this.keys.start>> | undefined;
    const { hello, info, tunnel } = await this.connection.dial(attempt, this.session, bookmark, password, async () => {
      nativeBundle = await this.keys.start(bookmark.host, bookmark.port, this.session.user.id);
      return nativeBundle.deviceId;
    });
    const link = this.connection.native;
    // Voice and text groups bind the same server ID: the one this connection reported.
    this.nativeServerId = info.serverId;
    this.nativeText = link ? new NativeText(link, info.serverId, this.keys, (op, data) => {
      if (this.connection.native !== link) return Promise.reject(new Error("Session changed"));
      return this.connection.request(op, data);
    }) : undefined;
    const me = hello.me as Me;
    const limits = hello.limits as { message?: number; file?: FileLimit; attachments?: VoiceState["attachmentLimits"] } | undefined;
    const prefs = loadVoicePrefs();
    // A reconnect keeps mute, deafen and away as they were: nobody comes back
    // talking after a drop. A new connection takes them from last time, as in TeamSpeak.
    const kept = reconnect
      ? { muted: this.state.muted, deafened: this.state.deafened, away: this.state.away, awayMessage: this.state.awayMessage }
      : { ...(prefs.rememberMute ? { muted: prefs.muted, deafened: prefs.deafened } : { muted: false, deafened: false }), away: false, awayMessage: "" };
    this.set({
      ...kept,
      attachmentLimits: limits?.attachments ?? IDLE.attachmentLimits,
      emojis: (hello.emojis as CustomEmoji[] | undefined) ?? [],
      server: hello.server as VoiceState["server"],
      me,
      channels: hello.channels as Channel[],
      categories: list<Category>(hello.categories) ?? [],
      features: strings(hello.features) ?? [],
      members: hello.members as Member[],
      service: hello.voice as VoiceService,
      messageLimit: limits?.message ?? IDLE.messageLimit,
      fileLimit: limits?.file ?? IDLE.fileLimit,
      roles: (list<Role>(hello.roles) ?? []).map(safeRole),
      overrides: groupOverrides(hello.overrides),
      channelPermissions: (hello.channelPermissions as Record<string, string[]> | undefined) ?? {},
      reads: readMarkers(hello.reads),
      bans: null,
      voiceElsewhere: null,
    });

    // This computer's device for the server, registered on every connect, and everyone else's, pinned.
    const bundle = nativeBundle ?? await this.keys.start(bookmark.host, bookmark.port, me.id);
    attempt.check();
    await this.keys.setDevices(hello.devices);
    attempt.check();
    this.set({ myDevices: this.keys.ownDevices(), history: this.keys.setHistory(hello.history ?? null) });
    const proof = link ? await this.keys.deviceProof(hello.challenge) : undefined;
    attempt.check();
    await this.connection.request("device.register", { bundle, proof }).catch((failure) => {
      if (link) throw failure;
      if (attempt.live) this.onNotice("Encryption isn't ready", failure instanceof Error ? failure.message : "This device could not be registered with the server.");
    });
    attempt.check();

    this.finishConnect(bookmark, password, info, tunnel.pin, reconnect);
  }

  /** The handshake finished: start everything that runs while connected. */
  private finishConnect(bookmark: Bookmark, password: string | undefined, info: ServerInfo, pin: string | undefined, reconnect: boolean): void {
    // Connecting on startup is the person's choice for this server: kept.
    const startup = findBookmark(bookmark)?.startup;
    const saved: Bookmark = { host: bookmark.host, port: bookmark.port, name: info.name, pin, serverId: info.serverId, ...(startup ? { startup } : {}) };
    saveBookmark(saved);
    this.target = { bookmark: saved, password };
    this.retries.stop();
    this.rejoin = null;
    this.restarting = null;
    // Registering replaced any stale connection of this device, so a channel
    // the member list still shows is another device's (see voiceOnOtherDevice).
    this.set({ phase: "connected", reconnect: null, voiceElsewhere: this.voiceOnOtherDevice() });
    this.stats.start();
    this.text.start();
    this.stopPrefs?.();
    // Settings saved anywhere in the app take effect at once.
    this.stopPrefs = onVoicePrefs((prefs) => {
      void this.media.applyPrefs(prefs).catch(() => undefined);
      if (this.state.phase === "connected") this.hotkeys.bind(prefs, true);
    });
    this.hotkeys.bind();
    this.report();
    this.away.watch();
    if (reconnect) this.text.reloadAll();
    // People who came or changed during the drop: a loaded Members panel list is fetched again.
    if (reconnect && this.state.knownMembers) {
      if (hasFeature(this.state, "members.list")) void this.listMembers().catch(() => undefined);
      else this.set({ knownMembers: null });
    }
    this.log.add("people", "link", `Connected to ${this.state.server?.name ?? "the server"}`);
    playSound("connected");
  }

  /**
   * Ends the connection for good and forgets the server. Also cancels a
   * connect in progress or a reconnect, and closes a "Couldn't reconnect" (or
   * any other ended) page.
   */
  async disconnect(): Promise<void> {
    this.forgetResume();
    return this.suspend();
  }

  /**
   * Disconnects as the app quits or the workspace closes: like disconnect(),
   * but the server and channel are kept for the next launch.
   */
  async suspend(): Promise<void> {
    this.forgetTarget();
    this.connecting = undefined;
    if (this.state.phase === "connected") playSound("disconnected");
    // Leaving clears the channel while the phase still says connected: that is not where the person was.
    this.closing = true;
    try {
      this.teardown(true);
      await this.media.leave();
      if (this.state.phase !== "idle" || this.state.ended) this.set(IDLE);
    } finally {
      this.closing = false;
    }
  }

  /** Lets go of everything this client holds, for when the session it belongs to ends. */
  dispose(): Promise<void> {
    clearInterval(this.bookmarkTimer);
    this.bookmarkTimer = undefined;
    window.removeEventListener("invid-bookmark-sync", this.syncChanged);
    window.removeEventListener("offline", this.wentOffline);
    window.removeEventListener("online", this.cameOnline);
    return this.suspend();
  }

  /** Forgets what to reconnect to, stopping any reconnecting. */
  private forgetTarget(): void {
    this.target = undefined;
    this.retries.stop();
    this.rejoin = null;
    this.restarting = null;
    this.lastServer = undefined;
  }

  /**
   * Closes the connection and stops what runs while connected. `forget`
   * (leaving the server for good) also wipes the keys and decrypted text
   * held in memory and the decrypted attachments.
   */
  private teardown(forget: boolean): void {
    this.events.forgotten.clear();
    this.voiceRoster = undefined;
    this.voiceGeneration = undefined;
    this.nativeText?.close();
    this.nativeText = undefined;
    this.connection.close();
    this.stats.stop();
    this.text.stop();
    this.typingNotes.stop();
    this.hotkeys.stop();
    this.away.stop(forget);
    this.stopPrefs?.();
    this.stopPrefs = undefined;
    this.keys.stop();
    if (forget) {
      this.keys.wipe();
      this.search.clear();
      this.transfers.dropBlobs();
    }
  }

  /**
   * The connection dropped without anyone asking: keep trying to return, to
   * the same channel. The loss is counted once, however many attempts follow.
   */
  private lost(): void {
    if (this.state.phase === "reconnecting") {
      // What an attempt had opened closed before it finished: that attempt failed.
      this.teardown(false);
      this.attemptFailed();
      return;
    }
    const target = this.target;
    const channelId = this.state.channelId;
    if (this.state.phase === "connected") playSound("connection_lost");
    this.teardown(false);
    void this.media.leave();
    // Lost while connecting: the connect in progress fails and cleans up.
    if (!target) return;
    const channel = channelId ? this.state.channels.find((item) => item.id === channelId) : undefined;
    this.rejoin = channel ? { id: channel.id, name: channel.name } : null;
    this.set({ channelId: null, speaking: [], members: [] });
    this.retries.begin(!navigator.onLine);
  }

  /** The attempts as the state shows them; the phase goes with them. Stopping is followed by the state it led to. */
  private showReconnect(status: RetryStatus | null): void {
    if (!status) return;
    this.set({ phase: "reconnecting", reconnect: { ...status, restarting: this.restarting, rejoin: this.rejoin?.name ?? null } });
  }

  /** One reconnect attempt, run by `retries`. */
  private async reconnect(): Promise<void> {
    const target = this.target;
    if (!target) return;
    const rejoin = this.rejoin;
    const attempt = this.connection.begin();
    try {
      await this.handshake(attempt, target.bookmark, target.password, true);
    } catch (failure) {
      // Overtaken (disconnected, a new connect, or the attempt's connection closed): that owns what happens next.
      if (!attempt.live || this.target !== target) return;
      recordDiagnostic("error", `reconnect failed: ${failure instanceof VoiceError ? failure.code : failure instanceof Error ? failure.name : "unknown"}`);
      this.teardown(false);
      if (retryable(failure)) this.attemptFailed();
      else this.end(refusal(failure));
      return;
    }
    // Another device joined voice while this one was away: it keeps it.
    if (rejoin && this.state.service === "running" && !this.state.voiceElsewhere) {
      this.join(rejoin.id).catch((failure) => {
        // Filled up while this person was away: say so, rather than leave them wondering.
        if (failure instanceof VoiceError && failure.code === "full") {
          this.onNotice("Not back in voice", `${rejoin.name} is full, so you weren't put back in voice.`);
        }
      });
    }
  }

  /** A reconnect attempt failed in a way worth trying again: the next one waits its turn, unless that was the last. */
  private attemptFailed(): void {
    if (!this.retries.failed()) this.end({ kind: "gave_up", message: "" });
  }

  /**
   * The server ended the connection on purpose, or reconnecting stopped. The
   * reason stays in `state.ended` until closed; "gave_up" keeps the target so
   * "Try again" can start over.
   */
  private end(reason: Omit<Ended, "server">, code = "ended"): void {
    // The kind and code only: a reason is someone else's words.
    recordDiagnostic("error", `connection ended: ${reason.kind}${reason.code ? ` (${reason.code})` : ""}`);
    // A connect in progress fails with the reason rather than as cancelled; the
    // screen that asked to connect shows it, so there's no ended page too.
    const connecting = this.connecting;
    if (connecting) this.endedConnect = { attempt: connecting, error: new VoiceError(code, endSentence(reason)) };
    const target = this.target;
    const { host, port } = target?.bookmark ?? this.state.address ?? { host: "", port: 0 };
    const server = { name: this.state.server?.name || target?.bookmark.name || host, host, port };
    if (reason.kind === "gave_up" && target && !connecting) {
      this.retries.stop();
      this.restarting = null;
      this.lastServer = this.state.server;
    } else {
      this.forgetTarget();
    }
    this.connecting = undefined;
    this.closing = true;
    this.teardown(true);
    void this.media.leave();
    this.set({ ...IDLE, ended: connecting ? null : { ...reason, server } });
    this.closing = false;
    // Kicked, banned, replaced or refused: the next launch doesn't go back.
    if (reason.kind !== "gave_up") this.forgetResume();
  }

  /** While reconnecting: starts the waiting attempt now. Offline, it tries anyway, without counting. */
  retryNow(): void {
    this.retries.retryNow();
  }

  /** After reconnecting gave up: starts over from attempt 1, to the same server and channel. */
  tryAgain(): void {
    const target = this.target;
    if (!target || this.state.phase !== "idle" || this.state.ended?.kind !== "gave_up") return;
    this.set({ ended: null, address: { host: target.bookmark.host, port: target.bookmark.port }, server: this.lastServer });
    this.retries.begin(!navigator.onLine);
    this.retries.retryNow();
  }

  /** Closes the page saying why the connection ended. After giving up, that also forgets the server. */
  dismissEnded(): void {
    if (!this.state.ended) return;
    if (this.state.phase === "idle") this.forgetTarget();
    this.set({ ended: null });
  }

  // Voice

  maySpeak(): boolean {
    const { channelId, me, phase, members } = this.state;
    const mine = members.find((member) => member.id === me?.id);
    return phase === "connected" && !!channelId && mine?.channelId === channelId &&
      !me?.serverMuted && !mine.serverMuted && this.canIn(channelId, "voice.speak");
  }

  testMicrophone(test?: import("./gate").Gate): void {
    this.media.setTest(test);
    this.set({ testingMic: !!test });
  }

  private async startMedia(channelId: string): Promise<void> {
    const link = this.connection.native;
    const { me, members, muted, deafened } = this.state;
    if (!link || !me || members.find((member) => member.id === me.id)?.channelId !== channelId) return;
    this.set({ channelId, voiceElsewhere: null });
    this.media.joinNative(link, channelId, me.id, muted, deafened, this.maySpeak(),
      (id) => this.state.members.find((member) => member.id === id)?.username ?? String(id));
  }

  async join(channelId: string): Promise<void> {
    if (channelId === this.state.channelId && this.state.media !== "failed" && this.state.media !== "off") return;
    if (!this.connection.native) throw new VoiceError("unsupported", "Native voice is unavailable.");
    // Taken before asking: the server's presence update, which comes first, moves it.
    const was = this.state.channelId;
    this.joins += 1;
    try {
      await this.connection.request("channel.join", { channelId });
    } finally {
      this.joins -= 1;
    }
    if (was && was !== channelId) playSound("channel_switched");
    await this.startMedia(channelId);
  }

  async leave(): Promise<void> {
    this.voiceGeneration = undefined;
    this.voiceRoster = undefined;
    this.set({ channelId: null });
    await Promise.all([this.media.leave(), this.connection.request("channel.leave").catch(() => undefined)]);
  }

  /** Tells the server what to show beside this person's name. */
  private report(): void {
    const { muted, deafened, away, awayMessage } = this.state;
    void this.connection.request("voice.state", { muted, deafened, away, awayMessage }).catch(() => undefined);
    const prefs = loadVoicePrefs();
    if (prefs.rememberMute && !this.away.holdingMute && (prefs.muted !== muted || prefs.deafened !== deafened)) {
      saveVoicePrefs({ ...prefs, muted, deafened });
    }
  }

  setMuted(muted: boolean): void {
    // Unmuting while deafened would talk into a channel you cannot hear.
    const deafened = muted ? this.state.deafened : false;
    if (muted !== this.state.muted) playSound(muted ? "mic_muted" : "mic_unmuted");
    else if (deafened !== this.state.deafened) playSound("sound_unmuted");
    this.set({ muted, deafened });
    this.media.setAudioState(muted, deafened);
    this.report();
  }

  setDeafened(deafened: boolean): void {
    if (deafened !== this.state.deafened) playSound(deafened ? "sound_muted" : "sound_unmuted");
    this.set({ deafened });
    this.media.setAudioState(this.state.muted, deafened);
    this.report();
  }

  /**
   * Starts sharing the screen, or switches what is shared, and remembers how
   * for next time. Resolves to the share as it started (`audio` false when
   * Windows refused the sound), or null when the system's picker was closed.
   */
  async startShare(choice: ShareChoice): Promise<ShareInfo | null> {
    const { height, fps, audio } = choice;
    saveVoicePrefs({ ...loadVoicePrefs(), shareHeight: height, shareFps: fps, shareAudio: audio });
    return this.media.startShare(choice);
  }

  async stopShare(): Promise<void> {
    await this.media.stopShare();
  }

  /** Asks the voice bar to open the screen share popover. */
  openShareMenu(): void {
    // The hotkey works with the app in the tray or minimised: the popover needs to be seen.
    showWindow();
    this.set({ sharePrompt: this.state.sharePrompt + 1 });
  }

  /** The picture this app's share sends, for its preview. */
  preview(element: HTMLVideoElement): (() => void) | undefined {
    return this.media.preview(element);
  }

  /** Silences or restores the sound of one person's screen share, for this person only. */
  setStreamMuted(userId: number, muted: boolean): void {
    this.media.setStreamMuted(userId, muted);
  }

  /** Shows this person as away (or back). `automatic` is for auto-away, which undoes itself on return. */
  setAway(away: boolean, message = "", automatic = false): void {
    this.away.set(away, message, automatic);
  }

  /** Called as the person types in a channel's message box. */
  typing(channelId: string): void {
    this.typingNotes.typing(channelId);
  }

  // Server log

  /** Empties the server log on this computer. */
  clearLog(): void {
    this.log.clear();
  }

  // Text

  /** Marks a channel's text as on screen (or nothing, with null). */
  view(channelId: string | null): void {
    this.viewing = channelId;
    this.text.view(channelId);
  }

  /**
   * Shows a channel's or thread's text: from the read marker when there is
   * something new, else at the present. With `earlier`, the page before the window.
   */
  loadText(channelId: string, earlier = false): Promise<void> {
    return earlier ? this.text.older(channelId) : this.text.open(channelId);
  }

  /** The page after the window, towards the present. */
  loadNewer(channelId: string): Promise<void> {
    return this.text.newer(channelId);
  }

  /**
   * Shows a message in its channel or thread: loads around it when it isn't
   * in the window, and lights it up. `state.jump` asks the screen to select it.
   */
  jumpTo(channelId: string, messageId: number): Promise<void> {
    return this.text.jumpTo(channelId, messageId);
  }

  /** Back to the newest messages. */
  jumpToPresent(channelId: string): Promise<void> {
    return this.text.present(channelId);
  }

  /** The reader is at the bottom with the window focused: moves the read marker (throttled). */
  markRead(channelId: string): void {
    this.text.markRead(channelId);
  }

  /** "Mark as read": up to the newest message, loaded or not. */
  markAllRead(channelId: string): Promise<void> {
    return this.text.markAllRead(channelId);
  }

  /** Marks a thread as open beside its channel (or none). */
  viewThread(threadId: string | null): void {
    this.text.viewThread(threadId);
  }

  /** A thread's channel, or the id itself for a channel. */
  parentOf(channelId: string): string {
    return this.state.threads[channelId]?.parentId ?? channelId;
  }

  /** Seconds between one person's messages in a channel or thread (0 is off). */
  slowmode(channelId: string): number {
    return this.text.slowmode(channelId);
  }

  /** Someone's name from the text loaded, for people not online. */
  private authorName(id: number): string | undefined {
    for (const text of Object.values(this.state.text)) {
      const found = text.messages.find((message) => message.author.id === id);
      if (found) return found.author.username;
    }
    return undefined;
  }

  // Pins and threads (community.md sections 6 and 7)

  pin(messageId: number, on: boolean): Promise<unknown> {
    return this.text.pin(messageId, on);
  }

  /** A channel's pinned messages, newest pin first, opened. */
  pins(channelId: string): Promise<TextMessage[]> {
    return this.text.pins(channelId);
  }

  /** A channel's open threads, or its archived ones; kept in `state.threads`. */
  listThreads(channelId: string, archived = false): Promise<Thread[]> {
    return this.threads.list(channelId, archived);
  }

  /** A thread by id, from `state.threads` or its channel's lists. */
  findThread(threadId: string, parentId: string): Promise<Thread | undefined> {
    return this.threads.find(threadId, parentId);
  }

  /** Starts a thread in a channel, from a message when given. */
  createThread(channelId: string, name: string, messageId?: number): Promise<Thread> {
    return this.threads.create(channelId, name, messageId);
  }

  /** Renames, archives, unarchives, locks or unlocks a thread. */
  updateThread(threadId: string, change: ThreadChange): Promise<Thread> {
    return this.threads.update(threadId, change);
  }

  /** Deletes a thread (its creator's channel managers, `text.manage`). */
  deleteThread(threadId: string): Promise<unknown> {
    return this.request("channel.delete", { channelId: threadId });
  }

  /** Sends a message, sealed: the server never gets its text, nor its attachments' keys. */
  sendText(channelId: string, body: string, attachments: SealedAttachment[] = [], replyTo: number | null = null): Promise<void> {
    return this.text.send(channelId, body, attachments, replyTo);
  }

  /** Replaces a message's text, sealed again with the same uid and attachments. */
  editText(message: TextMessage, body: string): Promise<void> {
    return this.text.edit(message, body);
  }

  /** Adds or takes back this person's reaction, showing it at once. */
  react(message: TextMessage, emoji: string, on: boolean): Promise<void> {
    return this.text.react(message, emoji, on);
  }

  deleteText(messageId: number): Promise<unknown> {
    return this.text.delete(messageId);
  }

  // Attachments and files

  /** Where a server emoji is shown from. It carries the session, so it is not for sharing. */
  mediaUrl(kind: "emojis", id: string): string {
    return this.transfers.mediaUrl(kind, id);
  }

  /** Where a category's custom icon is shown from, or null if its path is not one. Not for sharing either. */
  categoryImageUrl(image: string): string | null {
    return this.transfers.categoryImageUrl(image);
  }

  /**
   * A blob: URL of an attachment, decrypted here. Release it when it is off
   * screen; the last few stay decrypted for a while.
   */
  acquireMedia(item: MediaItem): Promise<string> {
    return this.transfers.acquireMedia(item);
  }

  releaseMedia(id: string): void {
    this.transfers.releaseMedia(id);
  }

  /**
   * Encrypts an image, video or sound and uploads it for a message about to
   * be sent. Its key, real name and type go in the sealed message. `onProgress` gets 0 to 1.
   */
  uploadAttachment(channelId: string, file: File, onProgress: (done: number) => void, signal?: AbortSignal): Promise<SealedAttachment> {
    return this.transfers.uploadAttachment(channelId, file, onProgress, signal);
  }

  /** A channel's files, newest first, with each one's sealed record opened. */
  listFiles(channelId: string): Promise<ChannelFile[]> {
    return this.transfers.listFiles(channelId);
  }

  deleteFile(fileId: string): Promise<unknown> {
    return this.transfers.deleteFile(fileId);
  }

  /** Downloads a file, decrypts it here and saves it under its real name. */
  saveFile(file: ChannelFile): Promise<string | null> {
    return this.transfers.saveFile(file);
  }

  /** Encrypts a file and uploads it to a channel, its name and key sealed beside it. `onProgress` is called with 0 to 1. `signal` cancels. */
  uploadFile(channelId: string, file: File, onProgress: (done: number) => void, signal?: AbortSignal): Promise<ChannelFile> {
    return this.transfers.uploadFile(channelId, file, onProgress, signal);
  }

  // Admin and roles. The server checks every one of these.

  private request<T extends Frame = Frame>(op: string, data: Frame = {}): Promise<T> {
    return this.connection.request<T>(op, data);
  }

  redeemKey(key: string): Promise<unknown> {
    return this.request("key.redeem", { key });
  }

  createChannel(input: Pick<Channel, "name" | "kind" | "topic"> & Partial<Pick<Channel, "bitrate" | "screenshare" | "slowmode" | "categoryId" | "description" | "userLimit">>): Promise<{ channel: Channel }> {
    return this.request("channel.create", input);
  }

  updateChannel(channelId: string, change: Partial<Pick<Channel, "name" | "topic" | "bitrate" | "screenshare" | "slowmode" | "categoryId" | "description" | "userLimit">> & { isDefault?: true }): Promise<unknown> {
    return this.request("channel.update", { channelId, ...change });
  }

  deleteChannel(channelId: string): Promise<unknown> {
    return this.request("channel.delete", { channelId });
  }

  reorderChannels(ids: string[]): Promise<unknown> {
    return this.request("channel.reorder", { ids });
  }

  createCategory(input: Pick<Category, "name" | "icon">): Promise<{ category: Category }> {
    return this.request("category.create", input);
  }

  updateCategory(id: string, change: Partial<Pick<Category, "name" | "icon">>): Promise<unknown> {
    return this.request("category.update", { categoryId: id, ...change });
  }

  /** Deletes a category; its channels stay, under no category. */
  deleteCategory(id: string): Promise<unknown> {
    return this.request("category.delete", { categoryId: id });
  }

  /** Pokes someone, with an optional note only their devices can read. */
  poke(userId: number, note = ""): Promise<void> {
    return this.pokes.send(userId, note);
  }

  /** Closes a poke on screen, or all of them. */
  dismissPoke(id?: number): void {
    if (id === undefined) this.pokes.dismissAll();
    else this.pokes.dismiss(id);
  }

  /**
   * Leaves this server for good (member.leave): the server drops this
   * person's roles and devices and closes the connection. Here, the reconnect
   * target goes the moment the server agrees, so its closing never starts a
   * reconnect; then this computer's device and keys for the account are
   * deleted and the connection is ended. A refusal changes nothing.
   */
  async leaveServer(): Promise<void> {
    await this.request("member.leave");
    this.forgetTarget();
    await this.keys.forgetAccount().catch(() => undefined);
    await this.disconnect();
  }

  /**
   * Gives this computer a new device on a server whose stored keys can't be
   * used (see deviceReset.ts): forgets the old device and keys, connects
   * again so a new one registers, then removes the old one from the server
   * when its ID could be read. The password and trusted certificate of the
   * current or saved connection are kept.
   */
  async resetDeviceKeys(bookmark: Bookmark): Promise<void> {
    const userId = this.session.user.id;
    const live = this.target && this.target.bookmark.host === bookmark.host && this.target.bookmark.port === bookmark.port;
    const password = live ? this.target?.password : undefined;
    const saved = findBookmark(bookmark) ?? bookmark;
    await resetDeviceKeys({
      oldDeviceId: () => this.keys.storedDeviceId(bookmark.host, bookmark.port, userId),
      forget: async () => {
        await this.disconnect();
        await this.keys.forgetDevice(bookmark.host, bookmark.port, userId);
      },
      reconnect: () => this.connect(saved, password),
      removeDevice: (deviceId) => this.removeDevice(deviceId),
    });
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

  // Roles, channel permissions, time-outs and bans (community.md sections 1, 2 and 8)

  createRole(input: Partial<Pick<Role, "colour" | "permissions" | "mentionable" | "hoist">> & { name: string }): Promise<{ role: Role }> {
    return this.request<{ role: Role }>("role.create", input).then(({ role }) => ({ role: safeRole(role) }));
  }

  updateRole(roleId: string, change: Partial<Pick<Role, "name" | "colour" | "permissions" | "mentionable" | "hoist">>): Promise<{ role: Role }> {
    return this.request<{ role: Role }>("role.update", { roleId, ...change }).then(({ role }) => ({ role: safeRole(role) }));
  }

  deleteRole(roleId: string): Promise<unknown> {
    return this.request("role.delete", { roleId });
  }

  /** Every role but everyone and Admin, bottom to top. */
  reorderRoles(roleIds: string[]): Promise<unknown> {
    return this.request("role.reorder", { roleIds });
  }

  /** Gives someone exactly these roles (not everyone). */
  setMemberRoles(userId: number, roleIds: string[]): Promise<unknown> {
    return this.request("member.roles", { userId, roleIds });
  }

  /** Sets a channel's override for everyone or a role; both lists empty removes it. */
  setChannelPermissions(channelId: string, target: string, allow: string[], deny: string[]): Promise<unknown> {
    return this.request("channel.permissions", { channelId, target, allow, deny });
  }

  /** Stops someone posting for `minutes` (up to 10080); 0 lifts it. */
  timeout(userId: number, minutes: number): Promise<unknown> {
    return this.request("member.timeout", { userId, minutes });
  }

  /**
   * Loads everyone the server has seen into `state.knownMembers` (servers with
   * `members.list`); `member.known` events keep it current. One request at a time.
   */
  listMembers(): Promise<KnownMember[]> {
    const serverId = this.state.server?.id;
    this.listingMembers ??= (async () => {
      this.knownChanges = [];
      // The server answers in pages by user id, with `more` while there are others.
      let known: KnownMember[] = [];
      let after: number | null = null;
      for (let page = 0; page < MEMBER_PAGES_MAX; page += 1) {
        const reply: { members: unknown; more?: unknown } = await this.request("member.list", after === null ? {} : { after });
        const members = (list<unknown>(reply.members) ?? []).map(cleanKnownMember).filter((item): item is KnownMember => item !== null);
        known.push(...members);
        const last = members.at(-1)?.userId;
        // A page that doesn't move on would ask for the same one forever.
        if (reply.more !== true || last === undefined || (after !== null && last <= after)) break;
        after = last;
      }
      // Changes that came meanwhile may be newer than the pages they were in.
      known = this.knownChanges.reduce((list, change) => change(list), known);
      // Another server's answer, after a disconnect and a new connect, is dropped.
      if (this.state.phase !== "idle" && this.state.server?.id === serverId) this.set({ knownMembers: known });
      return known;
    })().finally(() => {
      this.listingMembers = null;
      this.knownChanges = null;
    });
    return this.listingMembers;
  }

  /** Loads the ban list into `state.bans`; the `bans` event keeps it current. */
  async loadBans(): Promise<Ban[]> {
    const { bans } = await this.request<{ bans: Ban[] }>("bans.list");
    this.set({ bans });
    return bans;
  }

  unban(userId: number): Promise<unknown> {
    return this.request("member.unban", { userId });
  }

  // Client info and security

  memberInfo(userId: number): Promise<MemberInfo> {
    return this.request<{ info: MemberInfo }>("member.info", { userId }).then((reply) => reply.info);
  }

  /** A person's security code, from their pinned devices (or this person's own). */
  securityCode(userId: number): Promise<string | null> {
    return this.keys.securityCode(userId);
  }

  /** Removes one of this person's other devices from the server: it gets no later keys. */
  removeDevice(deviceId: string): Promise<unknown> {
    return this.request("device.remove", { deviceId });
  }

  deviceTrust(userId: number) {
    return this.keys.trust(userId);
  }

  async confirmCode(userId: number, code: string): Promise<void> {
    await this.keys.confirmCode(userId, code);
    this.text.devicesChanged();
    this.set({ myDevices: this.keys.ownDevices() });
    if (this.state.keysChanged.includes(userId)) this.set({ keysChanged: this.state.keysChanged.filter((id) => id !== userId) });
  }
}
