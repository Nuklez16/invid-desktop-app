// Being away (by hand, or automatically after the person leaves the
// computer), talking counted as activity, and who is typing.

import { systemIdleMs } from "../../app/presence";
import { loadVoicePrefs } from "./prefs";
import type { StateStore, VoiceState } from "./state";

/** How often auto-away checks for input. */
const AWAY_CHECK_MS = 15_000;
/** How often talking is reported as activity, at most. */
const ACTIVITY_EVERY_MS = 10_000;
/** How long a typing notice lasts without another. */
const TYPING_SHOWN_MS = 6_000;
/** How often this app says its person is typing, at most. */
const TYPING_EVERY_MS = 2_500;

export interface AwayHost {
  readonly store: StateStore;
  request(op: string, data?: Record<string, unknown>): Promise<unknown>;
  setMuted(muted: boolean): void;
  setDeafened(deafened: boolean): void;
  /** Tells the server what to show beside this person's name. */
  report(): void;
}

export class Away {
  private timer?: number;
  private lastInput = Date.now();
  private lastActivity = 0;
  /** Mute and deafen before going away, to restore on return. Kept across a reconnect. */
  private beforeAway?: { muted: boolean; deafened: boolean };
  private automatic = false;
  private readonly sawInput = () => { this.lastInput = Date.now(); };

  constructor(private readonly host: AwayHost) {}

  /** Whether mute and deafen are the away state's, not the person's own. */
  get holdingMute(): boolean {
    return Boolean(this.beforeAway);
  }

  /** Goes away after the person leaves the computer, and comes back when they return. */
  watch(): void {
    window.clearInterval(this.timer);
    for (const type of ["pointerdown", "keydown"]) window.addEventListener(type, this.sawInput, { passive: true, capture: true });
    this.timer = window.setInterval(() => void this.check(), AWAY_CHECK_MS);
  }

  /** Stops watching. `forget` also drops what mute and deafen were before going away (leaving the server for good). */
  stop(forget: boolean): void {
    window.clearInterval(this.timer);
    this.timer = undefined;
    for (const type of ["pointerdown", "keydown"]) window.removeEventListener(type, this.sawInput, { capture: true });
    if (forget) {
      this.beforeAway = undefined;
      this.automatic = false;
    }
  }

  /** People talking in the channel: this person talking is activity the server cannot see for itself. */
  speaking(ids: number[]): void {
    const me = this.host.store.state.me?.id;
    if (me === undefined || !ids.includes(me) || Date.now() - this.lastActivity <= ACTIVITY_EVERY_MS) return;
    this.lastActivity = Date.now();
    this.host.request("activity").catch(() => undefined);
  }

  private async check(): Promise<void> {
    const state = this.host.store.state;
    if (state.phase !== "connected") return;
    const prefs = loadVoicePrefs();
    const idle = Math.min((await systemIdleMs()) ?? Infinity, Date.now() - this.lastInput, Date.now() - this.lastActivity);
    const now = this.host.store.state;
    if (!now.away && prefs.autoAwayMinutes > 0 && idle >= prefs.autoAwayMinutes * 60_000) this.set(true, prefs.awayMessage, true);
    else if (now.away && this.automatic && idle < AWAY_CHECK_MS) this.set(false);
  }

  /** Shows this person as away (or back). `automatic` is for auto-away, which undoes itself on return. */
  set(away: boolean, message = "", automatic = false): void {
    const { store } = this.host;
    if (away === store.state.away && message === store.state.awayMessage) return;
    const prefs = loadVoicePrefs();
    this.automatic = away && automatic;
    if (away && prefs.awayMutes && !store.state.away) {
      this.beforeAway = { muted: store.state.muted, deafened: store.state.deafened };
      store.set({ away, awayMessage: message.trim().slice(0, 80) });
      this.host.setMuted(true);
      this.host.setDeafened(true);
    } else if (!away && this.beforeAway) {
      const { muted, deafened } = this.beforeAway;
      this.beforeAway = undefined;
      store.set({ away: false, awayMessage: "" });
      this.host.setDeafened(deafened);
      this.host.setMuted(muted);
    } else {
      store.set({ away, awayMessage: away ? message.trim().slice(0, 80) : "" });
      this.host.report();
    }
  }
}

/** Who is typing, and saying when this person is. */
export class Typing {
  private typedAt = 0;
  private timer?: number;

  constructor(private readonly store: StateStore, private readonly request: (op: string, data: Record<string, unknown>) => Promise<unknown>) {}

  /** Called as the person types in a channel's message box. */
  typing(channelId: string): void {
    const now = Date.now();
    if (now - this.typedAt < TYPING_EVERY_MS) return;
    this.typedAt = now;
    this.request("typing", { channelId }).catch(() => undefined);
  }

  /** This person sent a message: the next keystroke says they are typing again. */
  sent(): void {
    this.typedAt = 0;
  }

  /** Someone else is typing. This person's own account, typing on another device, is not shown. */
  someone(channelId: string, userId: number): void {
    const { typing, me } = this.store.state;
    if (userId === me?.id) return;
    const channel = { ...typing[channelId], [userId]: performance.now() + TYPING_SHOWN_MS };
    this.store.set({ typing: { ...typing, [channelId]: channel } });
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => this.prune(), TYPING_SHOWN_MS + 50);
  }

  stopped(channelId: string, userId: number): void {
    const { typing } = this.store.state;
    if (!typing[channelId]?.[userId]) return;
    const { [userId]: _gone, ...rest } = typing[channelId];
    this.store.set({ typing: { ...typing, [channelId]: rest } });
  }

  private prune(): void {
    const now = performance.now();
    const typing: VoiceState["typing"] = {};
    let next = Infinity;
    for (const [channelId, people] of Object.entries(this.store.state.typing)) {
      const left = Object.entries(people).filter(([, until]) => until > now);
      if (left.length) typing[channelId] = Object.fromEntries(left);
      for (const [, until] of left) next = Math.min(next, until);
    }
    this.store.set({ typing });
    if (next !== Infinity) this.timer = window.setTimeout(() => this.prune(), next - now + 50);
  }

  stop(): void {
    window.clearTimeout(this.timer);
    this.timer = undefined;
  }
}
