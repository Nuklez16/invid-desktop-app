// Screen shares in a channel: the ones being watched, whose sound this person
// has silenced, and sharing this app's own screen.

import type { LocalTrackPublication, Room } from "livekit-client";

/** The most a screen share is captured and sent at. */
export const SCREEN_SHARE = { width: 1920, height: 1080, frameRate: 30, maxBitrate: 4_000_000 };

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

/** Starts or stops sharing the screen in `room`. Resolves whether it is now shared. */
export async function shareScreen(room: Room, on: boolean): Promise<boolean> {
  if (!on) {
    await room.localParticipant.setScreenShareEnabled(false);
    return false;
  }
  const { width, height, frameRate, maxBitrate } = SCREEN_SHARE;
  let publication: LocalTrackPublication | undefined;
  try {
    publication = await room.localParticipant.setScreenShareEnabled(
      true,
      { audio: true, resolution: { width, height, frameRate }, contentHint: "detail", selfBrowserSurface: "exclude" },
      { screenShareEncoding: { maxBitrate, maxFramerate: frameRate }, simulcast: false },
    );
  } catch (failure) {
    // Closing the picker is not an error.
    if ((failure as DOMException)?.name === "NotAllowedError") return false;
    throw failure;
  }
  // The capture size above is a preference; this makes 1080p the ceiling
  // for a larger display.
  await publication?.track?.mediaStreamTrack
    .applyConstraints({ width: { max: width }, height: { max: height }, frameRate: { max: frameRate } })
    .catch(() => undefined);
  return Boolean(publication);
}
