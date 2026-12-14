// The share list and controls. The native session owns all frames.
import type { CaptureSource } from "./capture";
import type { ShareSettings } from "./captureWire";

/** Someone's screen in the channel. Attach it to a <video> to watch. */
export interface ScreenShare {
  userId: number;
  username: string;
  /** Whether this person has silenced the share's sound for themselves. */
  muted: boolean;
  attach(element: HTMLVideoElement): () => void;
}

/** The shares in the room, by track, and whose share sound is silenced here. */
export class ScreenShares {
  private readonly screens = new Map<string, Omit<ScreenShare, "muted">>();
  /** People whose screen share sound is silenced here, until the app closes. */
  private readonly quiet = new Set<number>();
  private allQuiet = false;

  /** `changed` is told the shares to show whenever they or their silencing change. */
  constructor(private readonly changed: (shares: ScreenShare[]) => void) {}

  /** Whether the sound of `userId`'s share is silenced here. */
  soundSettings() {
    return { quietAll: this.allQuiet, quietShares: [...this.quiet] };
  }

  isQuiet(userId: number): boolean {
    return this.allQuiet || this.quiet.has(userId);
  }

  add(key: string, share: Omit<ScreenShare, "muted">): void {
    this.screens.set(key, share);
    this.emit();
  }

  remove(key: string): void {
    if (this.screens.delete(key)) this.emit();
  }

  /** Forgets every share, without telling: the room is gone. */
  clear(): void {
    this.screens.clear();
  }

  /** Silences or restores the sound of one person's screen share. */
  setMuted(userId: number, muted: boolean): void {
    if (muted) this.quiet.add(userId);
    else this.quiet.delete(userId);
    this.emit();
  }

  /** Silences or restores the sound of every screen share. Returns the new state. */
  toggleAll(): boolean {
    this.allQuiet = !this.allQuiet;
    if (!this.allQuiet) this.quiet.clear();
    this.emit();
    return this.allQuiet;
  }

  emit(): void {
    this.changed([...this.screens.values()].map((share) => ({ ...share, muted: this.isQuiet(share.userId) })));
  }
}

/** What to share: a screen or window picked in the app, or null to ask the system's picker. */
export interface ShareChoice extends ShareSettings {
  source: CaptureSource | null;
  /** Linux: the app whose sound goes with the share (with `audio`). */
  soundFrom?: string | null;
}

/** This app's own share, while it runs. `audio` is whether its sound is actually sent. */
export interface ShareInfo extends ShareSettings {
  /** The screen or window shared, as named in the picker or by the system. */
  name: string;
  kind: "screen" | "window" | null;
}
