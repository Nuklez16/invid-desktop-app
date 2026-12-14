// Threads (community.md section 7 of invid-voice-server): channels of their
// own for text, started from a message or in a channel, opened beside it.
// Their text lives in `state.text` under the thread id like any channel's,
// and their keys are their own epochs (KeyManager keys by that id).

import type { StateStore } from "./state";
import type { Thread } from "./types";

export interface ThreadHost {
  readonly store: StateStore;
  request<T extends Record<string, unknown>>(op: string, data: Record<string, unknown>): Promise<T>;
  /** A thread was deleted: its text goes. */
  forget(threadId: string): void;
}

/** What `thread.update` can change. */
export type ThreadChange = Partial<Pick<Thread, "name" | "archived" | "locked">>;

/** Threads by most recent activity first, as the server lists them. */
export const byActivity = (a: Thread, b: Thread) => (b.lastAt ?? b.createdAt) - (a.lastAt ?? a.createdAt);

export class Threads {
  private readonly host: ThreadHost;
  constructor(host: ThreadHost) { this.host = host; }

  private get state() {
    return this.host.store.state;
  }

  private keep(threads: Thread[]): void {
    if (!threads.length) return;
    const next = { ...this.state.threads };
    for (const thread of threads) next[thread.id] = thread;
    this.host.store.set({ threads: next });
  }

  /** A channel's open threads, or its archived ones. */
  async list(channelId: string, archived = false): Promise<Thread[]> {
    const { threads } = await this.host.request<{ threads: Thread[] }>("threads.list", { channelId, archived });
    this.keep(threads ?? []);
    return threads ?? [];
  }

  /** A thread by id, asking its channel's lists when it isn't known yet. */
  async find(threadId: string, parentId: string): Promise<Thread | undefined> {
    const known = this.state.threads[threadId];
    if (known) return known;
    for (const archived of [false, true]) {
      const found = (await this.list(parentId, archived)).find((thread) => thread.id === threadId);
      if (found) return found;
    }
    return undefined;
  }

  /** Starts a thread in a channel, from a message when given. */
  async create(channelId: string, name: string, messageId?: number): Promise<Thread> {
    const { thread } = await this.host.request<{ thread: Thread }>("thread.create", { channelId, name, ...(messageId ? { messageId } : {}) });
    this.keep([thread]);
    return thread;
  }

  async update(threadId: string, change: ThreadChange): Promise<Thread> {
    const { thread } = await this.host.request<{ thread: Thread }>("thread.update", { threadId, ...change });
    this.keep([thread]);
    return thread;
  }

  /** The `thread` event: made, renamed, archived or locked. */
  changed(thread: Thread): void {
    if (thread && typeof thread.id === "string") this.keep([thread]);
  }

  /** The `thread.deleted` event. */
  deleted(threadId: string): void {
    if (this.state.threads[threadId]) {
      const { [threadId]: _gone, ...threads } = this.state.threads;
      this.host.store.set({ threads });
    }
    this.host.forget(threadId);
  }
}

/** Parent summaries can arrive before an encrypted reply finishes opening.
 * For a thread with an origin, that summary already counts replies through
 * lastAt. Standalone threads have no parent message to reconcile them. */
export function countLiveReply(thread: Thread, createdAt: number): Thread {
  if (thread.originId !== null && thread.lastAt !== null && thread.lastAt >= createdAt) return thread;
  return { ...thread, count: thread.count + 1, lastAt: Math.max(thread.lastAt ?? createdAt, createdAt) };
}
