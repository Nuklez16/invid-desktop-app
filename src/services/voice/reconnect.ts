// The counting and timing of reconnect attempts after a lost connection,
// apart from what an attempt does (client.ts runs it). Attempts are numbered
// from 1; before each one there is a wait from RETRY_MS. Reconnecting stops
// after RETRY_LIMIT failed attempts. While the computer is offline failures
// are not counted and an uncounted attempt runs every OFFLINE_RETRY_MS (the
// computer's word on being offline can be wrong), and when it is back the
// waiting attempt runs at once.

import type { Reconnect } from "./state.ts";

/** How many times a lost connection is retried before giving up. */
export const RETRY_LIMIT = 15;
/** Waits before attempts 1, 2, 3 and so on; the last repeats. */
export const RETRY_MS = [2_000, 5_000, 10_000, 30_000];
/** While offline, how often an uncounted attempt runs anyway. */
export const OFFLINE_RETRY_MS = RETRY_MS.at(-1)!;

/** What the attempts look like, for `Reconnect` in the state. */
export type RetryStatus = Pick<Reconnect, "attempt" | "trying" | "nextAt" | "waitMs" | "offline">;

/** Time and timers, injected so tests can run them by hand. */
export interface Clock {
  now(): number;
  setTimeout(run: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

const SYSTEM_CLOCK: Clock = {
  now: () => Date.now(),
  setTimeout: (run, ms) => globalThis.setTimeout(run, ms),
  clearTimeout: (handle) => globalThis.clearTimeout(handle as number),
};

export interface RetriesHost {
  /** Run an attempt now. Report how it ended with `failed` (or `stop` once connected). */
  attempt(): void;
  /** The status changed; null once reconnecting has stopped. */
  changed(status: RetryStatus | null): void;
}

export class Retries {
  private status: RetryStatus | null = null;
  private timer?: unknown;
  /** Whether the running attempt counts towards the limit: not one started while offline. */
  private counted = true;

  private readonly host: RetriesHost;
  private readonly clock: Clock;

  constructor(host: RetriesHost, clock: Clock = SYSTEM_CLOCK) {
    this.host = host;
    this.clock = clock;
  }

  get current(): RetryStatus | null {
    return this.status;
  }

  /** A connection was lost: attempt 1 waits its turn, or waits for the computer to be online. */
  begin(offline: boolean): void {
    this.cancel();
    this.status = { attempt: 1, trying: false, nextAt: null, waitMs: null, offline };
    if (offline) this.waitOffline();
    else this.wait();
  }

  /**
   * The running attempt failed in a way worth trying again. Returns false,
   * having stopped, when that was the last attempt allowed.
   */
  failed(): boolean {
    const status = this.status;
    if (!status) return false;
    const counted = this.counted && !status.offline;
    if (counted && status.attempt >= RETRY_LIMIT) {
      this.stop();
      return false;
    }
    this.status = { ...status, attempt: counted ? status.attempt + 1 : status.attempt, trying: false, nextAt: null, waitMs: null };
    if (status.offline) this.waitOffline();
    else this.wait();
    return true;
  }

  /** Starts the waiting attempt at once. Offline it runs anyway, without counting. Nothing while one runs. */
  retryNow(): void {
    const status = this.status;
    if (!status || status.trying) return;
    this.run(!status.offline);
  }

  /** The computer went offline (uncounted attempts only) or came back (the waiting attempt runs now). */
  setOffline(offline: boolean): void {
    const status = this.status;
    if (!status || status.offline === offline) return;
    this.cancel();
    this.status = { ...status, offline, nextAt: null, waitMs: null };
    // An attempt running when the connection went keeps running; if it fails, it isn't counted.
    if (status.trying) this.emit();
    else if (offline) this.waitOffline();
    else this.run(true);
  }

  /** Reconnecting is over: connected, given up, or disconnected. */
  stop(): void {
    this.cancel();
    if (!this.status) return;
    this.status = null;
    this.host.changed(null);
  }

  private wait(): void {
    const status = this.status!;
    const waitMs = RETRY_MS[Math.min(status.attempt - 1, RETRY_MS.length - 1)];
    this.status = { ...status, trying: false, nextAt: this.clock.now() + waitMs, waitMs };
    this.timer = this.clock.setTimeout(() => {
      this.timer = undefined;
      this.run(true);
    }, waitMs);
    this.emit();
  }

  /** Offline: the next attempt, uncounted, after OFFLINE_RETRY_MS. No countdown is shown. */
  private waitOffline(): void {
    this.timer = this.clock.setTimeout(() => {
      this.timer = undefined;
      this.run(false);
    }, OFFLINE_RETRY_MS);
    this.emit();
  }

  private run(counted: boolean): void {
    this.cancel();
    this.counted = counted;
    this.status = { ...this.status!, trying: true, nextAt: null, waitMs: null };
    this.emit();
    this.host.attempt();
  }

  private cancel(): void {
    if (this.timer === undefined) return;
    this.clock.clearTimeout(this.timer);
    this.timer = undefined;
  }

  private emit(): void {
    this.host.changed(this.status);
  }
}
