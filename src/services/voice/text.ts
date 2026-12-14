// Text chat in a server's channels and threads: a window of each one's
// history (paging.ts, community.md section 9 of invid-voice-server), live
// messages, edits, reactions, deletes, read markers and pins, each message
// opened (decrypted) here in the order it came.

import { emitIncoming } from "./incoming";
import type { KeyManager } from "./keys";
import { PendingAlerts } from "./pendingAlerts";
import { extractMentions, hasMentions, mentionLimitError } from "./mentions";
import {
  firstUnread, holds, markTarget, openingRequest, PAGE_SIZE, windowOf, withLive, withNewer, withOlder, type Page,
} from "./paging";
import { countLiveReply } from "./threads";
import { playSound } from "./sounds";
import { EMPTY_TEXT, type ChannelText, type StateStore } from "./state";
import { VoiceError, type OpenedText, type Reply, type SealedAttachment, type TextMessage } from "./types";

/** How often keys are asked for again while messages on screen wait for them. */
const KEYS_RETRY_MS = 15_000;
/** Read markers go to the server at most this often per channel. */
const MARK_EVERY_MS = 1_500;

/** Waiting for its key, or given up on as never shared: either opens if the key comes. */
const unopened = (plain?: OpenedText) => plain?.status === "waiting" || (plain?.status === "failed" && plain.reason === "unshared");
const waiting = (plain?: OpenedText) => plain?.status === "waiting";

/** The refusals that say when to try again (protocol.md, Slow mode and anti-spam). */
export const WAIT_CODES: ReadonlySet<string> = new Set(["slow_mode", "slow_down", "timed_out"]);

export interface TextHost {
  readonly store: StateStore;
  readonly keys: KeyManager;
  request<T extends Record<string, unknown>>(op: string, data: Record<string, unknown>): Promise<T>;
  /** This person sent a message. */
  sent(): void;
  /** Whether this person may skip slow mode in a channel or thread (`text.bypassSlowmode`). */
  bypassesSlowmode(channelId: string): boolean;
}

interface HistoryReply extends Record<string, unknown> {
  messages: TextMessage[];
  hasBefore?: boolean;
  hasAfter?: boolean;
  hasMore?: boolean;
}

export class TextChannels {
  /** The channel and the thread whose text is on screen, so new messages there are read. */
  private viewing: string | null = null;
  private viewingThread: string | null = null;
  /** Text events are handled in order, as each waits for its text to be opened. */
  private queue: Promise<void> = Promise.resolve();
  private reopenTimers = new Map<string, number>();
  /** Live messages that came before their key, to notify once they open. */
  private alerts = new PendingAlerts<TextMessage>();
  private retryTimer?: number;
  /** Edits, deletes and reactions that came while a page loaded, to apply over it. */
  private updatedWhileLoading = new Map<string, Map<number, Partial<TextMessage>>>();
  /** Live messages that came while a page that replaces the window loaded. */
  private arrivedWhileLoading = new Map<string, TextMessage[]>();
  /** The newest load per channel: an older one finishing late is dropped. */
  private loads = new Map<string, number>();
  private anchorSeq = 0;
  private jumpSeq = 0;
  /** Read markers: when each channel was last marked, the id sent, and a trailing timer. */
  private markedAt = new Map<string, number>();
  private markSent = new Map<string, number>();
  private markTimers = new Map<string, number>();

  constructor(private readonly host: TextHost) {}

  private get state() {
    return this.host.store.state;
  }

  private textOf(channelId: string): ChannelText {
    return this.state.text[channelId] ?? EMPTY_TEXT;
  }

  private patch(channelId: string, change: (text: ChannelText) => ChannelText): void {
    const current = this.state.text[channelId] ?? EMPTY_TEXT;
    this.host.store.set({ text: { ...this.state.text, [channelId]: change(current) } });
  }

  private marker(channelId: string): number {
    return this.state.reads[channelId]?.lastReadId ?? 0;
  }

  private isThread(channelId: string): boolean {
    return Boolean(this.state.threads[channelId]) && !this.state.channels.some((channel) => channel.id === channelId);
  }

  /** Starts asking again, every so often, for keys that messages on screen wait for. */
  start(): void {
    window.clearInterval(this.retryTimer);
    this.retryTimer = window.setInterval(() => this.retryWaiting(), KEYS_RETRY_MS);
  }

  /** Stops the timers, as the connection closes. */
  stop(): void {
    window.clearInterval(this.retryTimer);
    this.retryTimer = undefined;
    for (const timer of this.reopenTimers.values()) clearTimeout(timer);
    this.reopenTimers.clear();
    this.alerts.clear();
    for (const timer of this.markTimers.values()) clearTimeout(timer);
    this.markTimers.clear();
    this.markSent.clear();
    this.markedAt.clear();
    this.updatedWhileLoading.clear();
    this.arrivedWhileLoading.clear();
    this.loads.clear();
  }

  /**
   * After a reconnect: what happened while away is not in what was loaded, so
   * every channel loads again when next shown, and those on screen now (from
   * the read marker, as on opening).
   */
  reloadAll(): void {
    const text: Record<string, ChannelText> = {};
    for (const [channelId, current] of Object.entries(this.state.text)) text[channelId] = { ...current, loaded: false, loading: false, paging: null };
    this.loads.clear();
    this.host.store.set({ text });
    for (const channelId of [this.viewing, this.viewingThread]) if (channelId) this.open(channelId).catch(() => undefined);
  }

  /** Runs text events one after another, each after its text is opened. */
  private inOrder(work: () => Promise<void>): void {
    this.queue = this.queue.then(work).catch(() => undefined);
  }

  /** A message with its sealed text, and that of what it answers, opened. */
  async openMessage(message: TextMessage): Promise<TextMessage> {
    const { keys } = this.host;
    const plain = message.deleted ? undefined : await keys.open(message.channelId, message.id, message.author.id, message.sealed ?? null);
    let replyTo = message.replyTo;
    if (replyTo && !replyTo.deleted) {
      replyTo = { ...replyTo, plain: await keys.open(message.channelId, replyTo.id, replyTo.author.id, replyTo.sealed ?? null) };
    }
    return { ...message, plain, replyTo };
  }

  /** A new message came from the server: shown, then passed on for notifications. */
  received(message: TextMessage): void {
    this.inOrder(async () => {
      const opened = await this.openMessage(message);
      this.add(opened);
      if (opened.plain?.status === "ok" && opened.plain.verified) {
        emitIncoming({ message: opened, opened: true, serverId: this.state.server?.id });
      } else if (waiting(opened.plain)) this.alerts.hold(message);
    });
  }

  /** Notifies held live messages of a channel that open, authenticated, now. */
  private alertHeld(channelId: string): void {
    this.inOrder(async () => {
      for (const { message, at } of this.alerts.take(channelId)) {
        const opened = await this.openMessage(message);
        if (opened.plain?.status === "ok" && opened.plain.verified) {
          emitIncoming({ message: opened, opened: true, serverId: this.state.server?.id });
        } else if (waiting(opened.plain)) this.alerts.hold(message, at);
      }
    });
  }

  /** A message was edited, deleted, reacted to, pinned or had its thread change. */
  updated(message: TextMessage, edited: boolean): void {
    if (edited || message.deleted) this.alerts.forget(message.channelId, message.id);
    this.inOrder(async () => {
      if (edited || message.deleted) return this.update(await this.openMessage(message));
      // Reactions, pins and thread summaries cannot replace authenticated content.
      const { channelId, id, reactions, pinnedAt, pinnedBy, thread } = message;
      const metadata = { reactions, pinnedAt, pinnedBy, thread };
      const updates = this.updatedWhileLoading.get(channelId);
      updates?.set(id, { ...updates.get(id), ...metadata });
      const existing = this.state.text[channelId]?.messages.find(item => item.id === id);
      if (existing) this.update({ ...existing, ...metadata });
    });
  }

  private add(message: TextMessage): void {
    const channelId = message.channelId;
    const current = this.state.text[channelId];
    const me = this.state.me?.id;
    const already = Boolean(current?.messages.some((item) => item.id === message.id));
    if (current?.loading) this.arrivedWhileLoading.get(channelId)?.push(message);
    // A channel not loaded yet gets it with its history. A window at the
    // present takes it; one showing older messages counts it for "Jump to present".
    if (current && (current.loaded || current.loading)) {
      const { window, added } = withLive({ messages: current.messages, hasBefore: current.hasMore, hasAfter: current.hasAfter }, message);
      if (added) {
        this.patch(channelId, (text) => ({ ...text, messages: window.messages, hasMore: window.hasBefore }));
      } else if (current.hasAfter && !holds({ messages: current.messages, hasBefore: false, hasAfter: true }, message.id) && message.author.id !== me) {
        this.patch(channelId, (text) => ({ ...text, newer: text.newer + 1 }));
      }
    }
    // The server sends no `thread` event for a message; its count and last time follow here.
    const thread = this.state.threads[channelId];
    if (thread && !already) {
      const next = countLiveReply(thread, message.createdAt);
      if (next !== thread) this.host.store.set({ threads: { ...this.state.threads, [channelId]: next } });
    }
    const seen = (this.viewing === channelId || this.viewingThread === channelId) && document.hasFocus();
    if (message.author.id !== me && channelId === this.state.channelId) playSound("message");
    // Threads are not in the sidebar, so they keep no unread count there.
    if (!seen && message.author.id !== me && !this.isThread(channelId)) {
      this.host.store.set({ unread: { ...this.state.unread, [channelId]: (this.state.unread[channelId] ?? 0) + 1 } });
    }
  }

  /** A message changed: it and the replies quoting it change. */
  private update(message: TextMessage): void {
    this.updatedWhileLoading.get(message.channelId)?.set(message.id, message);
    // A thread's origin carries its summary: the thread's own record follows it.
    const ref = message.thread;
    const thread = ref ? this.state.threads[ref.id] : undefined;
    if (ref && thread && (thread.count !== ref.count || thread.lastAt !== ref.lastAt || thread.name !== ref.name)) {
      this.host.store.set({ threads: { ...this.state.threads, [ref.id]: { ...thread, count: ref.count, lastAt: ref.lastAt, name: ref.name } } });
    }
    const reply: Reply = {
      id: message.id,
      author: { id: message.author.id, username: message.author.username },
      body: message.body.slice(0, 160),
      sealed: message.deleted ? null : message.sealed,
      plain: message.plain,
      deleted: message.deleted,
      attachments: message.deleted ? 0 : message.attachments.length,
    };
    if (!this.state.text[message.channelId]) return;
    this.patch(message.channelId, (text) => ({
      ...text,
      messages: text.messages.map((item) => (item.id === message.id ? message : item.replyTo?.id === message.id ? { ...item, replyTo: reply } : item)),
    }));
  }

  /** Text keys for a channel arrived: messages there that waited for one open now. */
  keysArrived(channelId: string): void {
    window.clearTimeout(this.reopenTimers.get(channelId));
    // Keys often come several at once; open once they have.
    this.reopenTimers.set(channelId, window.setTimeout(() => {
      this.reopenTimers.delete(channelId);
      this.host.store.set({ keysTick: this.state.keysTick + 1 });
      this.reopen(channelId, unopened);
      this.alertHeld(channelId);
    }, 30));
  }

  /** Opens again the messages in a channel whose text `which` says to. */
  private reopen(channelId: string, which: (plain?: OpenedText) => boolean): void {
    if (!this.state.text[channelId]?.messages.some((item) => which(item.plain) || which(item.replyTo?.plain))) return;
    this.inOrder(async () => {
      const messages = this.state.text[channelId]?.messages ?? [];
      const opened = new Map<number, TextMessage>();
      for (const item of messages) {
        if (which(item.plain) || which(item.replyTo?.plain)) opened.set(item.id, await this.openMessage(item));
      }
      this.patch(channelId, (text) => ({ ...text, messages: text.messages.map((item) => opened.get(item.id) ?? item) }));
    });
  }

  /**
   * Asks again for the keys of loaded channels with messages that wait for
   * one, then opens those again: any that have waited long enough are shown
   * as never shared and are not asked for again.
   */
  private retryWaiting(): void {
    for (const [channelId, text] of Object.entries(this.state.text)) {
      if (!text.messages.some((item) => waiting(item.plain) || waiting(item.replyTo?.plain))) continue;
      this.host.keys.sync(channelId, true).catch(() => undefined).then(() => this.reopen(channelId, waiting));
    }
  }

  /** Someone's device came (back): it may hold keys a waiting message needs. */
  devicesChanged(): void {
    for (const [channelId, text] of Object.entries(this.state.text)) {
      if (text.messages.some((item) => waiting(item.plain) || waiting(item.replyTo?.plain))) this.host.keys.sync(channelId, true).catch(() => undefined);
    }
  }

  /** Marks a channel's text as on screen (or nothing, with null). */
  view(channelId: string | null): void {
    this.viewing = channelId;
    if (channelId && this.state.unread[channelId]) {
      const { [channelId]: _read, ...unread } = this.state.unread;
      this.host.store.set({ unread });
    }
  }

  /** Marks a thread as open beside its channel (or none, with null). */
  viewThread(threadId: string | null): void {
    this.viewingThread = threadId;
  }

  // Paging (community.md section 9)

  /** Fetches a page of history and opens it. */
  private async page(channelId: string, query: Record<string, unknown>): Promise<Page<TextMessage>> {
    // The channel's keys first, so the page opens as it arrives.
    await this.host.keys.sync(channelId).catch(() => undefined);
    const reply = await this.host.request<HistoryReply>("text.history", { channelId, ...query });
    const messages: TextMessage[] = [];
    for (const message of reply.messages ?? []) messages.push(await this.openMessage(message));
    return { messages, hasBefore: Boolean(reply.hasBefore ?? reply.hasMore), hasAfter: Boolean(reply.hasAfter) };
  }

  /**
   * Loads a page and joins it to the window with `apply`. A page that
   * replaces the window (`replace`) always runs and supersedes others; one
   * at either end waits for nothing and is skipped while another loads.
   */
  private async load(
    channelId: string,
    kind: "replace" | "older" | "newer",
    query: Record<string, unknown>,
    apply: (text: ChannelText, page: Page<TextMessage>) => ChannelText,
  ): Promise<void> {
    if (kind !== "replace" && this.textOf(channelId).loading) return;
    const token = (this.loads.get(channelId) ?? 0) + 1;
    this.loads.set(channelId, token);
    this.patch(channelId, (text) => ({ ...text, loading: true, paging: kind === "replace" ? null : kind }));
    this.updatedWhileLoading.set(channelId, new Map());
    this.arrivedWhileLoading.set(channelId, []);
    try {
      const page = await this.page(channelId, query);
      // Live events were handled while the page opened: run after them, so
      // what they changed wins over the page's older copy.
      await new Promise<void>((done) => this.inOrder(async () => {
        try {
          if (this.loads.get(channelId) !== token) return;
          const updates = this.updatedWhileLoading.get(channelId);
          const arrived = this.arrivedWhileLoading.get(channelId) ?? [];
          this.updatedWhileLoading.delete(channelId);
          this.arrivedWhileLoading.delete(channelId);
          this.patch(channelId, (text) => {
            let next = apply(text, { ...page, messages: page.messages.map((message) => ({ ...message, ...updates?.get(message.id) })) });
            // Messages that came while a window at the present was asked for belong at its end.
            for (const message of arrived) {
              const { window, added } = withLive({ messages: next.messages, hasBefore: next.hasMore, hasAfter: next.hasAfter }, message);
              if (added) next = { ...next, messages: window.messages, hasMore: window.hasBefore };
            }
            return { ...next, loaded: true, loading: false, paging: null, newer: next.hasAfter ? next.newer : 0 };
          });
        } finally {
          done();
        }
      }));
    } catch (failure) {
      if (this.loads.get(channelId) === token) {
        this.updatedWhileLoading.delete(channelId);
        this.arrivedWhileLoading.delete(channelId);
        this.patch(channelId, (text) => ({ ...text, loading: false, paging: null }));
      }
      throw failure;
    }
  }

  private anchor(to: "bottom" | "divider" | "message", id: number | null = null): ChannelText["anchor"] {
    return { to, id, seq: ++this.anchorSeq };
  }

  /**
   * Shows a channel or thread: from the read marker with a "New messages"
   * line when something arrived since it was last read, otherwise at the
   * present. One already loaded keeps its window.
   */
  async open(channelId: string): Promise<void> {
    const current = this.textOf(channelId);
    const me = this.state.me?.id;
    if (current.loading) return;
    if (current.loaded) {
      const marker = this.marker(channelId);
      const unread = firstUnread(current.messages, marker, me);
      this.patch(channelId, (text) => ({ ...text, divider: unread ? marker : null, anchor: unread ? this.anchor("divider", unread.id) : this.anchor("bottom") }));
      return;
    }
    const marker = this.marker(channelId);
    let wantPresent = false;
    await this.load(channelId, "replace", openingRequest(marker), (text, page) => {
      const window = windowOf(page);
      const unread = firstUnread(window.messages, marker, me);
      // Read up to here, but the window around the marker does not reach the present: show the present instead.
      wantPresent = !unread && window.hasAfter;
      return {
        ...text,
        messages: window.messages,
        hasMore: window.hasBefore,
        hasAfter: window.hasAfter,
        newer: 0,
        divider: unread ? marker : null,
        anchor: unread ? this.anchor("divider", unread.id) : this.anchor("bottom"),
      };
    });
    if (wantPresent) await this.present(channelId);
  }

  /** Loads the page before the window, keeping the reader's place (the list holds it). */
  older(channelId: string): Promise<void> {
    const text = this.textOf(channelId);
    if (!text.loaded || !text.hasMore || !text.messages.length) return Promise.resolve();
    const before = text.messages[0].id;
    return this.load(channelId, "older", { before, limit: PAGE_SIZE }, (current, page) => {
      const window = withOlder({ messages: current.messages, hasBefore: current.hasMore, hasAfter: current.hasAfter }, page);
      return { ...current, messages: window.messages, hasMore: window.hasBefore, hasAfter: window.hasAfter };
    });
  }

  /** Loads the page after the window, towards the present. */
  newer(channelId: string): Promise<void> {
    const text = this.textOf(channelId);
    if (!text.loaded || !text.hasAfter || !text.messages.length) return Promise.resolve();
    const after = text.messages[text.messages.length - 1].id;
    return this.load(channelId, "newer", { after, limit: PAGE_SIZE }, (current, page) => {
      const window = withNewer({ messages: current.messages, hasBefore: current.hasMore, hasAfter: current.hasAfter }, page);
      return { ...current, messages: window.messages, hasMore: window.hasBefore, hasAfter: window.hasAfter };
    });
  }

  /** Shows the newest messages: the window at the present, scrolled to the bottom. */
  async present(channelId: string): Promise<void> {
    const text = this.textOf(channelId);
    if (text.loaded && !text.hasAfter) {
      this.patch(channelId, (current) => ({ ...current, newer: 0, anchor: this.anchor("bottom") }));
      return;
    }
    await this.load(channelId, "replace", { limit: PAGE_SIZE }, (current, page) => {
      const window = windowOf(page);
      return { ...current, messages: window.messages, hasMore: window.hasBefore, hasAfter: window.hasAfter, newer: 0, anchor: this.anchor("bottom") };
    });
  }

  /**
   * Shows a message in its channel or thread, loading the history around it
   * when the window doesn't hold it, and lights it up. Also asks the screen
   * to select that channel or thread (`state.jump`).
   */
  async jumpTo(channelId: string, messageId: number): Promise<void> {
    this.host.store.set({ jump: { channelId, messageId, seq: ++this.jumpSeq } });
    const text = this.textOf(channelId);
    if (text.loaded && holds({ messages: text.messages, hasBefore: false, hasAfter: false }, messageId)) {
      this.patch(channelId, (current) => ({ ...current, anchor: this.anchor("message", messageId) }));
      return;
    }
    let found = true;
    await this.load(channelId, "replace", { around: messageId, limit: PAGE_SIZE }, (current, page) => {
      const window = windowOf(page);
      found = holds(window, messageId);
      return { ...current, messages: window.messages, hasMore: window.hasBefore, hasAfter: window.hasAfter, newer: 0, anchor: this.anchor(found ? "message" : "bottom", found ? messageId : null) };
    });
    if (!found) throw new VoiceError("not_found", "That message was deleted or can't be found.");
  }

  // Read markers (community.md section 4)

  /**
   * The reader is at the bottom of a window at the present with the window
   * focused: marks the newest message read, at most every second and a half.
   */
  markRead(channelId: string): void {
    const text = this.textOf(channelId);
    const already = Math.max(this.marker(channelId), this.markSent.get(channelId) ?? 0);
    if (!text.loaded || markTarget({ messages: text.messages, hasBefore: text.hasMore, hasAfter: text.hasAfter }, already) === null) return;
    if (this.markTimers.has(channelId)) return;
    const wait = Math.max(0, (this.markedAt.get(channelId) ?? 0) + MARK_EVERY_MS - Date.now());
    this.markTimers.set(channelId, window.setTimeout(() => {
      this.markTimers.delete(channelId);
      const now = this.textOf(channelId);
      const sent = Math.max(this.marker(channelId), this.markSent.get(channelId) ?? 0);
      const target = markTarget({ messages: now.messages, hasBefore: now.hasMore, hasAfter: now.hasAfter }, sent);
      if (target === null) return;
      this.sendMark(channelId, target);
    }, wait));
  }

  private sendMark(channelId: string, messageId: number): Promise<unknown> {
    this.markedAt.set(channelId, Date.now());
    this.markSent.set(channelId, messageId);
    return this.host.request("read.mark", { channelId, messageId }).catch(() => {
      if (this.markSent.get(channelId) === messageId) this.markSent.delete(channelId);
    });
  }

  /** "Mark as read": the newest message in the channel, loaded or not. */
  async markAllRead(channelId: string): Promise<void> {
    const text = this.textOf(channelId);
    let newest = text.loaded && !text.hasAfter ? text.messages.at(-1)?.id : undefined;
    if (newest === undefined) {
      const reply = await this.host.request<HistoryReply>("text.history", { channelId, limit: 1 });
      newest = reply.messages?.at(-1)?.id;
    }
    if (newest !== undefined && newest > this.marker(channelId)) await this.sendMark(channelId, newest);
  }

  // Sending

  /** The slow mode of a channel or thread, in seconds. */
  slowmode(channelId: string): number {
    const channel = this.state.channels.find((item) => item.id === channelId);
    if (channel) return channel.slowmode ?? 0;
    const thread = this.state.threads[channelId];
    if (!thread) return 0;
    return thread.slowmode ?? this.state.channels.find((item) => item.id === thread.parentId)?.slowmode ?? 0;
  }

  private waitUntil(channelId: string, until: number): void {
    if (until <= Date.now()) return;
    this.host.store.set({ slowUntil: { ...this.state.slowUntil, [channelId]: until } });
  }

  /** A refusal that says when to try again: the message box waits until then. */
  private refused(channelId: string, failure: unknown): void {
    if (failure instanceof VoiceError && WAIT_CODES.has(failure.code) && failure.retryAfter) this.waitUntil(channelId, Date.now() + failure.retryAfter);
  }

  /**
   * Sends a message, sealed: the server never gets its text, nor its
   * attachments' keys. Mentions in the body go with it as metadata and,
   * sealed, under its signature (plaintext v2).
   */
  async send(channelId: string, body: string, attachments: SealedAttachment[] = [], replyTo: number | null = null): Promise<void> {
    const mentions = extractMentions(body);
    const tagged = hasMentions(mentions);
    const tooMany = mentionLimitError(mentions);
    if (tooMany) throw new VoiceError("invalid", tooMany);
    const sealed = await this.host.keys.seal(channelId, body, attachments, undefined, tagged ? mentions : undefined);
    let message: TextMessage;
    try {
      ({ message } = await this.host.request<{ message: TextMessage }>("text.send", {
        channelId, sealed, attachmentIds: attachments.map((item) => item.id), replyTo, ...(tagged ? { mentions } : {}),
      }));
    } catch (failure) {
      this.refused(channelId, failure);
      throw failure;
    }
    const returned = message.sealed;
    if (message.channelId !== channelId || message.author.id !== this.state.me?.id || !returned ||
        returned.v !== sealed.v || returned.generation !== sealed.generation || returned.mls !== sealed.mls ||
        returned.device !== sealed.device || returned.epoch !== sealed.epoch || returned.iv !== sealed.iv ||
        returned.ct !== sealed.ct || message.body !== "") throw new VoiceError("identity", "The server returned a different message.");
    this.host.sent();
    const seconds = this.slowmode(channelId);
    if (seconds > 0 && !this.host.bypassesSlowmode(channelId)) this.waitUntil(channelId, Date.now() + seconds * 1000);
    const opened = await this.openMessage(message);
    this.inOrder(async () => this.add(opened));
    // Sending while looking at older messages goes to the present, where it is.
    if (this.textOf(channelId).hasAfter) await this.present(channelId).catch(() => undefined);
  }

  /** Replaces a message's text, sealed again with the same uid and attachments, and its mentions. */
  async edit(message: TextMessage, body: string): Promise<void> {
    if (message.plain?.status !== "ok" && message.plain?.status !== "plain") throw new VoiceError("invalid", "This message can't be decrypted, so it can't be edited.");
    const opened = message.plain.status === "ok" ? message.plain : undefined;
    const mentions = extractMentions(body);
    const tagged = hasMentions(mentions);
    const tooMany = mentionLimitError(mentions);
    if (tooMany) throw new VoiceError("invalid", tooMany);
    const sealed = await this.host.keys.seal(message.channelId, body, opened?.attachments ?? [], opened?.uid, tagged ? mentions : undefined);
    try {
      await this.host.request("text.edit", { messageId: message.id, sealed, ...(tagged ? { mentions } : {}) });
    } catch (failure) {
      this.refused(message.channelId, failure);
      throw failure;
    }
  }

  /** Adds or takes back this person's reaction, showing it at once. */
  async react(message: TextMessage, emoji: string, on: boolean): Promise<void> {
    const me = this.state.me?.id;
    if (me === undefined) return;
    const apply = (adding: boolean) => this.patch(message.channelId, (text) => ({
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
      await this.host.request(on ? "reaction.add" : "reaction.remove", { messageId: message.id, emoji });
    } catch (failure) {
      apply(!on);
      throw failure;
    }
  }

  delete(messageId: number): Promise<unknown> {
    return this.host.request("text.delete", { messageId });
  }

  // Pins (community.md section 6)

  pin(messageId: number, on: boolean): Promise<unknown> {
    return this.host.request(on ? "message.pin" : "message.unpin", { messageId });
  }

  /** A channel's pinned messages, newest pin first, opened. */
  async pins(channelId: string): Promise<TextMessage[]> {
    await this.host.keys.sync(channelId).catch(() => undefined);
    const { messages } = await this.host.request<{ messages: TextMessage[] }>("pins.list", { channelId });
    const opened: TextMessage[] = [];
    for (const message of messages ?? []) opened.push(await this.openMessage(message));
    return opened;
  }

  /** The `pins` event: an open pins list reloads. */
  pinsChanged(channelId: string): void {
    this.host.store.set({ pinsChanged: { ...this.state.pinsChanged, [channelId]: (this.state.pinsChanged[channelId] ?? 0) + 1 } });
  }

  /** A thread was deleted: its text goes. */
  forget(channelId: string): void {
    if (!this.state.text[channelId]) return;
    const { [channelId]: _gone, ...text } = this.state.text;
    this.host.store.set({ text });
  }
}

