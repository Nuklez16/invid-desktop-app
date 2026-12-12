// Tells the server how this app's media connection is doing, every second
// while connected, so anyone's client info can show it.

import type { MediaCounters } from "./media";

/** How often this app tells the server its media figures, for client info. */
const STATS_EVERY_MS = 1_000;

export interface StatsHost {
  counters(): Promise<MediaCounters | null>;
  report(figures: Record<string, number>): Promise<unknown>;
}

export class StatsReporter {
  private timer?: number;
  private last?: { at: number; counters: MediaCounters };

  constructor(private readonly host: StatsHost) {}

  start(): void {
    this.stop();
    this.timer = window.setInterval(() => void this.tick(), STATS_EVERY_MS);
  }

  stop(): void {
    window.clearInterval(this.timer);
    this.timer = undefined;
    this.last = undefined;
  }

  private async tick(): Promise<void> {
    const counters = await this.host.counters().catch(() => null);
    if (!counters) {
      this.last = undefined;
      return;
    }
    const now = performance.now();
    const last = this.last;
    this.last = { at: now, counters };
    // Totals that went down mean a new media connection: start again.
    if (!last || counters.bytesSent < last.counters.bytesSent || counters.bytesReceived < last.counters.bytesReceived) return;
    const seconds = (now - last.at) / 1000;
    if (seconds <= 0) return;
    const lossOf = (lost: number, passed: number) => (lost + passed > 0 ? Math.max(0, (lost / (lost + passed)) * 100) : 0);
    const sent = counters.packetsSent - last.counters.packetsSent;
    const lostSent = counters.lostSent - last.counters.lostSent;
    this.host.report({
      bytesSent: counters.bytesSent,
      bytesReceived: counters.bytesReceived,
      rateSent: (counters.bytesSent - last.counters.bytesSent) / seconds,
      rateReceived: (counters.bytesReceived - last.counters.bytesReceived) / seconds,
      lossSent: sent > 0 ? Math.min(100, Math.max(0, (lostSent / sent) * 100)) : 0,
      lossReceived: lossOf(counters.lostReceived - last.counters.lostReceived, counters.packetsReceived - last.counters.packetsReceived),
      voiceBitrate: counters.voiceBitrate,
    }).catch(() => undefined);
  }
}
