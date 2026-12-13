// Live messages that arrived before their text key (the key and the message
// come on different streams, in no set order). Each is notified once if it
// opens, authenticated, soon after; older or excess ones are dropped quietly.

/** How long after arriving a message may still notify. */
export const ALERT_WINDOW_MS = 120_000;
/** The most messages held per channel. */
export const ALERTS_PER_CHANNEL = 50;

export class PendingAlerts<T extends { id: number; channelId: string }> {
  private held = new Map<string, Map<number, { message: T; at: number }>>();
  private readonly now: () => number;

  constructor(now: () => number = Date.now) {
    this.now = now;
  }

  /** `at` keeps a message's first arrival when it is held again. */
  hold(message: T, at = this.now()): void {
    const channel = this.held.get(message.channelId) ?? new Map();
    this.held.set(message.channelId, channel);
    channel.set(message.id, { message, at });
    // Maps keep insertion order: drop the oldest past the limit.
    for (const id of channel.keys()) {
      if (channel.size <= ALERTS_PER_CHANNEL) break;
      channel.delete(id);
    }
  }

  /** Takes a channel's held messages still in the window. Hold again any that still wait. */
  take(channelId: string): { message: T; at: number }[] {
    const channel = this.held.get(channelId);
    this.held.delete(channelId);
    const since = this.now() - ALERT_WINDOW_MS;
    return [...channel?.values() ?? []].filter((item) => item.at >= since);
  }

  /** A message that was edited or deleted meanwhile no longer notifies. */
  forget(channelId: string, id: number): void {
    this.held.get(channelId)?.delete(id);
  }

  clear(): void {
    this.held.clear();
  }
}
