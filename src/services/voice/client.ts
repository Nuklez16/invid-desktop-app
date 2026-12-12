// The app's connection to one self-hosted voice server. Screens read `state`
// through `useVoice` and call the methods here; the work is done by:
//
//   state.ts          the state screens see, and useVoice
//   connection.ts     tunnel, session, WebSocket requests, attempts and reconnect timing
//   events.ts         the server's events applied to the state
//   text.ts           channel text: history, live messages, edits, reactions
//   transfers.ts      attachments and channel files, encrypted here
//   away.ts           away, auto-away, activity and typing
//   serverLog.ts      the server log
//   hotkeyActions.ts  what hotkeys do, and keeping them bound
//   stats.ts          media figures for client info
//   keys.ts, media.ts end-to-end keys, and the channel's voice and screen shares

import type { Session } from "../api/auth";
import { Away, Typing } from "./away";
import { saveBookmark, type Bookmark } from "./bookmarks";
import { givenUp, retryable, ServerConnection, type Attempt, type Frame } from "./connection";
import { applyEvent, type EventHost } from "./events";
import { HotkeyActions } from "./hotkeyActions";
import { KeyManager } from "./keys";
import { Media, NO_VOICE_ENCRYPTION } from "./media";
import { loadVoicePrefs, onVoicePrefs, saveVoicePrefs } from "./prefs";
import { ServerLog } from "./serverLog";
import { playSound } from "./sounds";
import { IDLE, StateStore, type VoiceState } from "./state";
import { StatsReporter } from "./stats";
import { TextChannels } from "./text";
import { Transfers } from "./transfers";
import {
  VoiceError,
  type Channel,
  type ChannelFile,
  type CustomEmoji,
  type FileLimit,
  type Me,
  type Member,
  type MemberInfo,
  type MediaItem,
  type SealedAttachment,
  type ServerInfo,
  type TextMessage,
  type VoiceService,
} from "./types";

export { serverLabel, useVoice, type ChannelText, type LogEntry, type LogKind, type VoiceState } from "./state";

export class VoiceClient {
  private readonly store = new StateStore();
  private readonly connection: ServerConnection;
  private readonly media: Media;
  private readonly keys: KeyManager;
  private readonly log: ServerLog;
  private readonly text: TextChannels;
  private readonly transfers: Transfers;
  private readonly away: Away;
  private readonly typingNotes: Typing;
  private readonly stats: StatsReporter;
  private readonly hotkeys: HotkeyActions;
  private readonly events: EventHost;
  /** What to reconnect to. The password is kept only while connected. */
  private target?: { bookmark: Bookmark; password?: string };
  /** The attempt of the `connect` call in progress, if any. */
  private connecting?: Attempt;
  /** Stops taking up saved settings; set while connected. */
  private stopPrefs?: () => void;
  /** Called with a short notice the shell shows as a toast. */
  onNotice: (title: string, message: string) => void = () => undefined;

  constructor(private readonly session: Session) {
    const store = this.store;
    const request = <T extends Frame = Frame>(op: string, data: Frame = {}) => this.connection.request<T>(op, data);
    this.connection = new ServerConnection({
      event: (frame) => applyEvent(this.events, frame),
      lost: () => this.lost(),
    });
    this.log = new ServerLog(store);
    this.media = new Media({
      status: (media, detail) => this.set({ media, mediaError: media === "failed" ? detail ?? "" : "" }),
      speaking: (speaking) => {
        this.set({ speaking });
        this.away.speaking(speaking);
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
      request: <T,>(op: string, data: Record<string, unknown>) => request(op, data) as unknown as Promise<T>,
      keysChanged: (ids) => {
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
      voiceChannel: () => this.state.channelId,
      voiceKey: (channelId, epoch, key) => {
        if (channelId === this.state.channelId) void this.media.setKey(key, epoch % 16).catch(() => undefined);
      },
    });
    this.typingNotes = new Typing(store, request);
    this.text = new TextChannels({ store, keys: this.keys, request, sent: () => this.typingNotes.sent() });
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
      setSharing: (on) => this.setSharing(on),
      setAway: (away, message) => this.setAway(away, message),
      disconnect: () => this.disconnect(),
      notice: (title, message) => this.onNotice(title, message),
    });
    this.events = {
      store,
      media: this.media,
      keys: this.keys,
      log: this.log,
      text: this.text,
      typing: this.typingNotes,
      notice: (title, message) => this.onNotice(title, message),
      end: (notice) => this.end(notice),
      startMedia: (channelId, token) => this.startMedia(channelId, token),
    };
  }

  get state(): VoiceState {
    return this.store.state;
  }

  subscribe(listener: () => void): () => void {
    return this.store.subscribe(listener);
  }

  private set(change: Partial<VoiceState>): void {
    this.store.set(change);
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
   * PasswordNeeded when it wants a password. Rejects with code "cancelled"
   * when it is disconnected (or another connect starts) before it finishes.
   */
  async connect(bookmark: Bookmark, password?: string): Promise<void> {
    await this.disconnect();
    this.set({ ...IDLE, phase: "connecting", address: { host: bookmark.host, port: bookmark.port } });
    const attempt = this.connection.begin();
    this.connecting = attempt;
    this.connection.resetRetries();
    try {
      await this.handshake(attempt, bookmark, password, false);
    } catch (failure) {
      // Only the connect still wanted cleans up: a cancel or a newer connect has taken over.
      if (this.connecting !== attempt) throw failure;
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
    const { hello, info, tunnel } = await this.connection.dial(attempt, this.session, bookmark, password);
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
      members: hello.members as Member[],
      service: hello.voice as VoiceService,
      messageLimit: limits?.message ?? IDLE.messageLimit,
      fileLimit: limits?.file ?? IDLE.fileLimit,
      notice: "",
    });

    // This computer's device for the server, registered on every connect, and everyone else's, pinned.
    const bundle = await this.keys.start(bookmark.host, bookmark.port, me.id);
    attempt.check();
    await this.keys.setDevices(hello.devices);
    attempt.check();
    this.set({ myDevices: this.keys.ownDevices(), history: this.keys.setHistory(hello.history ?? null) });
    await this.connection.request("device.register", { bundle }).catch((failure) => {
      if (attempt.live) this.onNotice("Encryption isn't ready", failure instanceof Error ? failure.message : "This device could not be registered with the server.");
    });
    attempt.check();

    this.finishConnect(bookmark, password, info, tunnel.pin, reconnect);
  }

  /** The handshake finished: start everything that runs while connected. */
  private finishConnect(bookmark: Bookmark, password: string | undefined, info: ServerInfo, pin: string | undefined, reconnect: boolean): void {
    const saved: Bookmark = { host: bookmark.host, port: bookmark.port, name: info.name, pin, serverId: info.serverId };
    saveBookmark(saved);
    this.target = { bookmark: saved, password };
    this.connection.connected();
    this.set({ phase: "connected" });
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
    this.log.add("people", "link", `Connected to ${this.state.server?.name ?? "the server"}`);
    playSound("connected");
  }

  /** Ends the connection for good and forgets the server. Also cancels a connect in progress. */
  async disconnect(): Promise<void> {
    this.target = undefined;
    this.connecting = undefined;
    if (this.state.phase === "connected") playSound("disconnected");
    this.teardown(true);
    await this.media.leave();
    if (this.state.phase !== "idle") this.set({ ...IDLE, notice: this.state.notice });
  }

  /**
   * Disconnects and lets go of everything this client holds, for when the
   * session it belongs to ends. Disconnecting already does as much; this
   * says so where a screen is done with the client.
   */
  dispose(): Promise<void> {
    return this.disconnect();
  }

  /**
   * Closes the connection and stops what runs while connected. `forget`
   * (leaving the server for good) also wipes the keys and decrypted text
   * held in memory and the decrypted attachments.
   */
  private teardown(forget: boolean): void {
    this.connection.close();
    this.stats.stop();
    this.text.stop();
    this.typingNotes.stop();
    this.hotkeys.stop();
    this.away.stop(forget);
    this.stopPrefs?.();
    this.stopPrefs = undefined;
    this.keys.stop();
    this.keys.forgetVoice();
    if (forget) {
      this.keys.wipe();
      this.transfers.dropBlobs();
    }
  }

  /** The connection dropped without anyone asking: keep trying to return. */
  private lost(): void {
    const target = this.target;
    const channelId = this.state.channelId;
    if (this.state.phase === "connected") playSound("connection_lost");
    this.teardown(false);
    void this.media.leave();
    // Lost while connecting: the connect in progress fails and cleans up.
    if (!target) return;
    this.set({ phase: "reconnecting", channelId: null, speaking: [], members: [] });
    this.connection.retryLater(() => void this.reconnect(target, channelId));
  }

  private async reconnect(target: NonNullable<VoiceClient["target"]>, channelId: string | null): Promise<void> {
    const attempt = this.connection.begin();
    try {
      await this.handshake(attempt, target.bookmark, target.password, true);
    } catch (failure) {
      // Overtaken (disconnected, or a new connect): what overtook it owns the connection now.
      if (!attempt.live || this.target !== target) return;
      if (retryable(failure)) this.lost();
      else this.end(givenUp(failure));
      return;
    }
    if (channelId && this.state.service === "running") this.join(channelId).catch(() => undefined);
  }

  /** The server ended the connection on purpose, or reconnecting can't succeed. */
  private end(notice: string): void {
    this.target = undefined;
    this.connecting = undefined;
    this.teardown(true);
    void this.media.leave();
    this.set({ ...IDLE, notice });
  }

  // Voice

  private async startMedia(channelId: string, token: string): Promise<void> {
    const tunnel = this.connection.tunnel;
    const channel = this.state.channels.find((item) => item.id === channelId);
    if (!tunnel || !channel) return;
    if (!(await this.media.canEncrypt())) {
      // Moved here by an admin, on a system that can't encrypt voice: out again.
      this.connection.request("channel.leave").catch(() => undefined);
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
    // Back in the same room (voice dropped and was rejoined, or moved into the
    // channel already in): the people in it did not change, so the server does
    // not rekey, and the voice keys already held are the room's. A new
    // channel gets its key from the server's rekey instead.
    if (this.state.channelId === channelId) await this.keys.replayVoice(channelId).catch(() => false);
  }

  async join(channelId: string): Promise<void> {
    if (channelId === this.state.channelId && this.state.media !== "failed" && this.state.media !== "off") return;
    if (!(await this.media.canEncrypt())) throw new VoiceError("unsupported", NO_VOICE_ENCRYPTION);
    // Taken before asking: the server's presence update, which comes first, moves it.
    const was = this.state.channelId;
    const { token } = await this.connection.request<{ token: string }>("channel.join", { channelId });
    if (was && was !== channelId) playSound("channel_switched");
    await this.startMedia(channelId, token);
  }

  async leave(): Promise<void> {
    this.set({ channelId: null });
    this.keys.forgetVoice();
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
    void this.media.setDeafened(deafened).then(() => this.media.setMuted(muted)).catch(() => undefined);
    this.report();
  }

  setDeafened(deafened: boolean): void {
    if (deafened !== this.state.deafened) playSound(deafened ? "sound_muted" : "sound_unmuted");
    this.set({ deafened });
    void this.media.setDeafened(deafened).catch(() => undefined);
    this.report();
  }

  async setSharing(on: boolean): Promise<void> {
    await this.media.setSharing(on);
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
    this.text.view(channelId);
  }

  /** Loads the newest page of a channel's text, or an earlier one. */
  loadText(channelId: string, earlier = false): Promise<void> {
    return this.text.load(channelId, earlier);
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
  saveFile(file: ChannelFile): Promise<void> {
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

  /** This person has seen that someone's keys changed. */
  acknowledgeKeys(userId: number): void {
    if (this.state.keysChanged.includes(userId)) this.set({ keysChanged: this.state.keysChanged.filter((id) => id !== userId) });
  }

  dismissNotice(): void {
    this.set({ notice: "" });
  }
}
