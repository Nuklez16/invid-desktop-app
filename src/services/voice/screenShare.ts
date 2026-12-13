// Screen shares in a channel: the ones being watched, whose sound this person
// has silenced, and sharing this app's own screen.
//
// A share of this app's own is of a screen or window picked in the app
// (capture.ts) where the native side can list them, and otherwise of what the
// system's picker gives. Either is published as the participant's screen
// share and encrypted like everything else in the room: the room's frame
// encryption sets itself on every sender it creates.

import type { LocalTrackPublication, Room } from "livekit-client";
import { canCaptureNatively, NativeCapture, type CaptureSource } from "./capture";
import { shareBitrate, shareBox, type ShareSettings } from "./captureWire";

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

/** What to share: a screen or window picked in the app, or null to ask the system's picker. */
export interface ShareChoice extends ShareSettings {
  source: CaptureSource | null;
}

/** This app's own share, while it runs. `audio` is whether its sound is actually sent. */
export interface ShareInfo extends ShareSettings {
  /** The screen or window shared, as named in the picker or by the system. */
  name: string;
  kind: "screen" | "window" | null;
}

/** The share's sound: stereo, and never paused in quiet passages as voice is. */
const SOUND = { dtx: false, red: false, forceStereo: true, audioPreset: { maxBitrate: 128_000 } };

/** A share's name when the system's picker chose it. */
function pickedName(track: MediaStreamTrack): { name: string; kind: ShareInfo["kind"] } {
  const surface = (track.getSettings() as { displaySurface?: string }).displaySurface;
  if (surface === "window") return { name: "A window", kind: "window" };
  if (surface === "browser") return { name: "A browser tab", kind: "window" };
  return { name: "Your screen", kind: "screen" };
}

/**
 * Sharing this app's screen in `room`. `changed` is told whenever the share
 * starts, switches or ends, and, when it ended by itself (the window closed,
 * capture failed), why. Once the room is gone (`dispose`) it is told nothing.
 */
export class OwnShare {
  private info: ShareInfo | null = null;
  private capture?: NativeCapture;
  private video?: LocalTrackPublication;
  private sound?: LocalTrackPublication;
  private disposed = false;

  constructor(private readonly room: Room, private readonly changed: (info: ShareInfo | null, ended?: string) => void) {}

  /** The picture being sent, for a preview. */
  get track(): MediaStreamTrack | undefined {
    return this.video?.track?.mediaStreamTrack;
  }

  /**
   * Starts sharing `choice`, or switches the running share to it. Resolves
   * null when the system's picker was closed without choosing.
   */
  async start(choice: ShareChoice): Promise<ShareInfo | null> {
    if (this.disposed) throw gone();
    const native = Boolean(choice.source) && canCaptureNatively();
    // A native capture and the system picker's track don't swap for each other.
    if (this.info && native !== Boolean(this.capture)) await this.stop();
    const info = native ? await this.startNative(choice) : await this.startPicked(choice);
    if (this.disposed) throw gone();
    this.info = info;
    this.emit(info);
    return info;
  }

  private async startNative(choice: ShareChoice): Promise<ShareInfo> {
    const source = choice.source!;
    const { Track } = await import("livekit-client");
    if (this.disposed) throw gone();
    const participant = this.room.localParticipant;
    // Published tracks are encrypted by the room; without that, nothing is sent.
    if (!participant.isE2EEEnabled) throw new Error("Your screen can't be shared without encryption.");
    const fresh = !this.capture;
    // Held from the start, so leaving the room while it starts stops it too.
    const capture: NativeCapture = this.capture ?? new NativeCapture({
      ended: (reason) => void this.ended(capture, reason),
      soundLost: () => void this.soundLost(capture),
    });
    this.capture = capture;
    // The capture this share holds, still: not ended, not given up for a room that's gone.
    const held = () => {
      if (capture !== this.capture) throw gone();
    };
    const encoding = { maxBitrate: shareBitrate(choice.height, choice.fps), maxFramerate: choice.fps };
    try {
      await capture.start({ source: source.id, ...shareBox(choice.height), fps: choice.fps, audio: choice.audio });
      held();
      if (fresh) {
        this.video = await participant.publishTrack(capture.video, { source: Track.Source.ScreenShare, simulcast: false, screenShareEncoding: encoding });
        held();
      } else {
        await limitSender(this.video?.track?.sender, encoding);
      }
      const sound = choice.audio ? capture.audio : null;
      if (sound && this.sound?.track?.mediaStreamTrack !== sound) {
        this.sound = await participant.publishTrack(sound, { source: Track.Source.ScreenShareAudio, ...SOUND });
        held();
      } else if (!sound && this.sound) {
        await this.dropSound();
      }
    } catch (failure) {
      // A failed start, or a switch that lost the capture, ends the share;
      // a capture already let go is only made sure of.
      if (capture !== this.capture) void capture.stop();
      else if (fresh || !capture.running) await this.stop();
      throw failure;
    }
    return { ...choice, audio: Boolean(this.sound), name: source.name, kind: source.kind };
  }

  private async startPicked(choice: ShareChoice): Promise<ShareInfo | null> {
    // The picker chooses again from scratch.
    if (this.info) await this.stop();
    const { width, height } = shareBox(choice.height);
    const frameRate = choice.fps;
    const participant = this.room.localParticipant;
    let publication: LocalTrackPublication | undefined;
    try {
      publication = await participant.setScreenShareEnabled(
        true,
        { audio: choice.audio, resolution: { width, height, frameRate }, contentHint: "detail", selfBrowserSurface: "exclude" },
        { screenShareEncoding: { maxBitrate: shareBitrate(choice.height, frameRate), maxFramerate: frameRate }, simulcast: false, ...(choice.audio ? SOUND : {}) },
      );
    } catch (failure) {
      // Closing the picker is not an error.
      if ((failure as DOMException)?.name === "NotAllowedError") return null;
      throw failure;
    }
    const track = publication?.track?.mediaStreamTrack;
    if (!publication || !track || this.disposed) return null;
    this.video = publication;
    // The system's own "Stop sharing" ends the track. A reconnect's
    // unpublishing does not: LiveKit publishes the same track again.
    track.addEventListener("ended", () => this.pickedEnded(track), { once: true });
    // The capture size above is a preference; this makes it the ceiling for a larger display.
    await track.applyConstraints({ width: { max: width }, height: { max: height }, frameRate: { max: frameRate } }).catch(() => undefined);
    const { Track } = await import("livekit-client");
    const audio = Boolean(participant.getTrackPublication(Track.Source.ScreenShareAudio));
    return { ...choice, audio, ...pickedName(track) };
  }

  /** Stops sharing. Says so through `changed` if a share was running. */
  async stop(): Promise<void> {
    const was = this.info;
    const capture = this.capture;
    this.release();
    if (capture) {
      await this.unpublish();
      await capture.stop();
    } else {
      this.video = this.sound = undefined;
      await this.room.localParticipant.setScreenShareEnabled(false).catch(() => undefined);
    }
    if (was) this.emit(null);
  }

  /** The room is gone, and the share with it. Nothing is told, now or later. */
  dispose(): void {
    this.disposed = true;
    const capture = this.capture;
    this.release();
    this.video = this.sound = undefined;
    void capture?.stop();
  }

  private emit(info: ShareInfo | null, ended?: string): void {
    if (!this.disposed) this.changed(info, ended);
  }

  private release(): void {
    this.info = null;
    this.capture = undefined;
  }

  private async unpublish(): Promise<void> {
    const tracks = [this.video?.track, this.sound?.track];
    this.video = this.sound = undefined;
    for (const track of tracks) if (track) await this.room.localParticipant.unpublishTrack(track, true).catch(() => undefined);
  }

  private async dropSound(): Promise<void> {
    const old = this.sound;
    this.sound = undefined;
    if (old?.track) await this.room.localParticipant.unpublishTrack(old.track, true).catch(() => undefined);
    this.capture?.dropSound();
  }

  /** The system picker's track ended: the system's own "Stop sharing" button. */
  private pickedEnded(track: MediaStreamTrack): void {
    if (this.capture || this.track !== track) return;
    void this.stop();
  }

  /** The native capture stopped by itself. */
  private async ended(capture: NativeCapture, reason: string): Promise<void> {
    if (capture !== this.capture) return;
    const was = this.info;
    this.release();
    await this.unpublish();
    if (was) this.emit(null, reason);
  }

  /** The native capture's sound stopped; the picture goes on. */
  private async soundLost(capture: NativeCapture): Promise<void> {
    if (capture !== this.capture) return;
    await this.dropSound();
    if (capture !== this.capture || !this.info) return;
    this.info = { ...this.info, audio: false };
    this.emit(this.info);
  }
}

const gone = () => new Error("The screen share has ended.");

/** Holds a running share's encoder to new settings, for a switch. */
async function limitSender(sender: RTCRtpSender | undefined, encoding: { maxBitrate: number; maxFramerate: number }): Promise<void> {
  const parameters = sender?.getParameters();
  if (!sender || !parameters?.encodings?.length) return;
  Object.assign(parameters.encodings[0], encoding);
  await sender.setParameters(parameters).catch(() => undefined);
}
