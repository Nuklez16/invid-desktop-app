// Text chat in a server's channels: history pages, live messages, edits,
// reactions and deletes, each opened (decrypted) here in the order it came.

import { playSound } from "./sounds";
import type { KeyManager } from "./keys";
import { EMPTY_TEXT, type ChannelText, type StateStore } from "./state";
import { VoiceError, type OpenedText, type Reply, type SealedAttachment, type TextMessage } from "./types";

/** How often keys are asked for again while messages on screen wait for them. */
const KEYS_RETRY_MS = 15_000;

/** Waiting for its key, or given up on as never shared: either opens if the key comes. */
const unopened = (plain?: OpenedText) => plain?.status === "waiting" || (plain?.status === "failed" && plain.reason === "unshared");
const waiting = (plain?: OpenedText) => plain?.status === "waiting";

export interface TextHost {
  readonly store: StateStore;
  readonly keys: KeyManager;
  request<T extends Record<string, unknown>>(op: string, data: Record<string, unknown>): Promise<T>;
  /** This person sent a message. */
  sent(): void;
}

export class TextChannels {
  /** The channel whose text is on screen, so new messages there are read. */
  private viewing: string | null = null;
  /** Text events are handled in order, as each waits for its text to be opened. */
  private queue: Promise<void> = Promise.resolve();
  private reopenTimers = new Map<string, number>();
  private retryTimer?: number;
  /** Edits, deletes and reactions that came while a channel's first page loaded, to apply over it. */
  private updatedWhileLoading = new Map<string, Map<number, TextMessage>>();

  constructor(private readonly host: TextHost) {}

  private get state() {
    return this.host.store.state;
  }

  private patch(channelId: string, change: (text: ChannelText) => ChannelText): void {
    const current = this.state.text[channelId] ?? EMPTY_TEXT;
    this.host.store.set({ text: { ...this.state.text, [channelId]: change(current) } });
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
    this.updatedWhileLoading.clear();
  }

  /**
   * After a reconnect: what happened while away is not in what was loaded, so
   * every channel loads again when next shown, and the one on screen now.
   */
  reloadAll(): void {
    const text: Record<string, ChannelText> = {};
    for (const [channelId, current] of Object.entries(this.state.text)) text[channelId] = { ...current, loaded: false, loading: false };
    this.host.store.set({ text });
    if (this.viewing) this.load(this.viewing).catch(() => undefined);
  }

  /** Runs text events one after another, each after its text is opened. */
  private inOrder(work: () => Promise<void>): void {
    this.queue = this.queue.then(work).catch(() => undefined);
  }

  /** A message with its sealed text, and that of what it answers, opened. */
  private async open(message: TextMessage): Promise<TextMessage> {
    const { keys } = this.host;
    const plain = message.deleted ? undefined : await keys.open(message.channelId, message.id, message.author.id, message.sealed ?? null);
    let replyTo = message.replyTo;
    if (replyTo && !replyTo.deleted) {
      replyTo = { ...replyTo, plain: await keys.open(message.channelId, replyTo.id, replyTo.author.id, replyTo.sealed ?? null) };
    }
    return { ...message, plain, replyTo };
  }

  /** A new message came from the server. */
  received(message: TextMessage): void {
    this.inOrder(async () => this.add(await this.open(message)));
  }

  /** A message was edited, deleted or reacted to. */
  updated(message: TextMessage): void {
    this.inOrder(async () => this.update(await this.open(message)));
  }

  private add(message: TextMessage): void {
    const current = this.state.text[message.channelId];
    // A channel not loaded yet gets it with its history. One loading now may
    // have asked for that page before the message was stored, so it is kept
    // and merged in when the page arrives.
    if ((current?.loaded || current?.loading) && !current.messages.some((item) => item.id === message.id)) {
      this.patch(message.channelId, (text) => ({ ...text, messages: [...text.messages, message] }));
    }
    const me = this.state.me?.id;
    const seen = this.viewing === message.channelId && document.hasFocus();
    if (message.author.id !== me && message.channelId === this.state.channelId) playSound("message");
    if (!seen && message.author.id !== me) {
      this.host.store.set({ unread: { ...this.state.unread, [message.channelId]: (this.state.unread[message.channelId] ?? 0) + 1 } });
    }
  }

  /** A message was edited, deleted or reacted to: it and the replies quoting it change. */
  private update(message: TextMessage): void {
    if (this.state.text[message.channelId]?.loading) {
      let updates = this.updatedWhileLoading.get(message.channelId);
      if (!updates) this.updatedWhileLoading.set(message.channelId, (updates = new Map()));
      updates.set(message.id, message);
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
    }, 30));
  }

  /** Opens again the messages in a channel whose text `which` says to. */
  private reopen(channelId: string, which: (plain?: OpenedText) => boolean): void {
    if (!this.state.text[channelId]?.messages.some((item) => which(item.plain) || which(item.replyTo?.plain))) return;
    this.inOrder(async () => {
      const messages = this.state.text[channelId]?.messages ?? [];
      const opened = new Map<number, TextMessage>();
      for (const item of messages) {
        if (which(item.plain) || which(item.replyTo?.plain)) opened.set(item.id, await this.open(item));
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

  /** Loads the newest page of a channel's text, or an earlier one. */
  async load(channelId: string, earlier = false): Promise<void> {
    const current = this.state.text[channelId] ?? EMPTY_TEXT;
    if (current.loading || (current.loaded && !earlier) || (earlier && !current.hasMore)) return;
    this.patch(channelId, (text) => ({ ...text, loading: true }));
    this.updatedWhileLoading.delete(channelId);
    try {
      // The channel's keys first, so the page opens as it arrives.
      await this.host.keys.sync(channelId).catch(() => undefined);
      const before = earlier ? current.messages[0]?.id : undefined;
      const page = await this.host.request<{ messages: TextMessage[]; hasMore: boolean }>("text.history", { channelId, before });
      const messages: TextMessage[] = [];
      for (const message of page.messages) messages.push(await this.open(message));
      // Live events were handled while the page opened: run after them, so
      // what they changed wins over the page's older copy.
      await new Promise<void>((done) => this.inOrder(async () => {
        const updates = this.updatedWhileLoading.get(channelId);
        this.updatedWhileLoading.delete(channelId);
        this.patch(channelId, (text) => {
          const known = new Set(messages.map((message) => message.id));
          const fresh = messages.map((message) => updates?.get(message.id) ?? message);
          // Reloading the newest page after a reconnect keeps earlier pages already shown, and whether there are more before them.
          const oldest = messages[0]?.id;
          const olderKept = !earlier && oldest !== undefined && text.messages.some((message) => message.id < oldest);
          return {
            messages: [...fresh, ...text.messages.filter((message) => !known.has(message.id))].sort((a, b) => a.id - b.id),
            hasMore: olderKept ? text.hasMore : page.hasMore,
            loaded: true,
            loading: false,
          };
        });
        done();
      }));
    } catch (failure) {
      this.updatedWhileLoading.delete(channelId);
      this.patch(channelId, (text) => ({ ...text, loading: false }));
      throw failure;
    }
  }

  /** Sends a message, sealed: the server never gets its text, nor its attachments' keys. */
  async send(channelId: string, body: string, attachments: SealedAttachment[] = [], replyTo: number | null = null): Promise<void> {
    const sealed = await this.host.keys.seal(channelId, body, attachments);
    const { message } = await this.host.request<{ message: TextMessage }>("text.send", { channelId, sealed, attachmentIds: attachments.map((item) => item.id), replyTo });
    this.host.sent();
    const opened = await this.open(message);
    this.inOrder(async () => this.add(opened));
  }

  /** Replaces a message's text, sealed again with the same uid and attachments. */
  async edit(message: TextMessage, body: string): Promise<void> {
    if (message.plain?.status !== "ok" && message.plain?.status !== "plain") throw new VoiceError("invalid", "This message can't be decrypted, so it can't be edited.");
    const opened = message.plain.status === "ok" ? message.plain : undefined;
    const sealed = await this.host.keys.seal(message.channelId, body, opened?.attachments ?? [], opened?.uid);
    await this.host.request("text.edit", { messageId: message.id, sealed });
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
}
