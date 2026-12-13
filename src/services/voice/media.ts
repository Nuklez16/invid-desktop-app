// Media controls for the signed-in session. Rust owns the devices,
// encryption, codecs, playout and transport.
import { recordDiagnostic } from "../diagnostics";
import { loadVoicePrefs, type VoicePrefs } from "./prefs";
import type { Gate } from "./gate";
import type { NativeConnection } from "./nativeConnection";
import { NativeShare } from "./nativeShare";
import { ScreenShares, type ScreenShare, type ShareChoice, type ShareInfo } from "./screenShare";

export type { ScreenShare, ShareChoice, ShareInfo };

/** Cumulative figures for the media connection since the channel was joined. */
export interface MediaCounters {
  bytesSent: number;
  bytesReceived: number;
  packetsSent: number;
  packetsReceived: number;
  /** Packets the other end reports missing, of those sent. */
  lostSent: number;
  lostReceived: number;
  /** The most the microphone encoder may use, in bits a second; 0 while it is closed. */
  voiceBitrate: number;
  /**
   * With Developer statistics on, or in debug builds. Local to the native
   * session, excluded from stats.report. timer1ms and audioPriority are
   * Windows only (null elsewhere).
   */
  diagnostics?: {
    maxAudioTickUs: number; jitterTargetMs: number; concealmentRequests: number; rttMs: number;
    lateTicks?: number; mostBlocksPerTick?: number; fecLossPercent?: number; frameMs?: number;
    timer1ms?: boolean | null; audioPriority?: boolean | null;
  };
}

export type MediaStatus = "off" | "connecting" | "on" | "reconnecting" | "failed";

export interface MediaEvents {
  status(status: MediaStatus, detail?: string): void;
  /** Ids of the people talking right now. */
  speaking(ids: number[], local: boolean): void;
  shares(shares: ScreenShare[]): void;
  /** This app's own screen share, or null when not sharing; `ended` says why it stopped by itself. */
  share(info: ShareInfo | null, ended?: string): void;
  /** The microphone could not be opened; the person is left muted. */
  micUnavailable(reason: string): void;
  /** Whether a voice key is in place, so media is encrypted and the microphone may open. */
  secured(on: boolean): void;
}

export class Media {
  private totals: MediaCounters | null = null;
  private native?: { link: NativeConnection; channelId: string; user: number; share: NativeShare; name: (id: number) => string };
  private readonly screens: ScreenShares;
  private prefs: VoicePrefs = loadVoicePrefs();
  private test?: Gate;
  private speaking = false;
  private remote: number[] = [];
  private pttHeld = false;
  private pushMuted = false;
  private deafened = false;
  private muted = false;
  private mayTalk = true;
  constructor(private readonly events: MediaEvents) {
    this.screens = new ScreenShares((shares) => events.shares(shares));
  }

  async counters(): Promise<MediaCounters | null> {
    return this.totals;
  }

  setStreamMuted(userId: number, muted: boolean): void {
    this.screens.setMuted(userId, muted);
    if (this.native) this.configure();
  }

  /** Silences or restores the sound of every screen share. Returns the new state. */
  toggleStreamsMuted(): boolean {
    const quiet = this.screens.toggleAll();
    if (this.native) this.configure();
    return quiet;
  }

  private local(speaking: boolean): void {
    if (this.speaking === speaking) return;
    this.speaking = speaking;
    this.notifySpeakers();
  }

  private notifySpeakers(): void {
    const me = this.native?.user;
    this.events.speaking(this.speaking && me !== undefined ? [me, ...this.remote] : this.remote, this.speaking);
  }

  joinNative(link: NativeConnection, channelId: string, user: number, muted: boolean, deafened: boolean, mayTalk: boolean, name: (id: number) => string): void {
    if (this.native?.channelId !== channelId) {
      void this.native?.share.stop().catch(() => undefined);
      this.events.share(null);
      this.events.secured(false);
      this.screens.clear();
      this.events.shares([]);
      this.native = { link, channelId, user, name, share: new NativeShare(link.port, channelId) };
    }
    this.prefs = loadVoicePrefs();
    this.muted = muted;
    this.deafened = deafened;
    this.mayTalk = mayTalk;
    this.remote = [];
    this.speaking = false;
    this.events.speaking([], false);
    this.events.status("on");
    this.configure();
  }

  nativeEvent(frame: Record<string, unknown>): void {
    if (!this.native || (frame.channelId !== undefined && frame.channelId !== this.native.channelId)) return;
    if (frame.event === "native.stats") {
      this.totals = frame.counters as MediaCounters;
      return;
    }
    if (frame.event === "native.share" && typeof frame.user === "number") {
      const user = frame.user;
      const { share, name } = this.native;
      if (frame.active) this.screens.add(String(user), { userId: user, username: name(user), attach: (element) => share.attach(user, element) });
      else this.screens.remove(String(user));
      return;
    }
    if (frame.event === "native.failure") {
      recordDiagnostic("native", frame.group ? "voice group failed; the server retries it" : frame.input ? "microphone unavailable" : "playback device unavailable");
      // A voice group that failed to form: the server retries it, and
      // native.secured already reports that media is paused.
      if (frame.group) return;
      if (frame.input) this.events.micUnavailable("Check your microphone and select an available device.");
      else this.events.status("failed", "Select an available playback device.");
      return;
    }
    if (frame.channelId !== this.native.channelId) return;
    if (frame.event === "native.secured") {
      this.events.secured(frame.active === true);
      if (frame.active) this.native.share.restore();
      else {
        this.screens.clear();
        this.events.shares([]);
      }
      this.remote = [];
      this.speaking = false;
      this.events.speaking([], false);
    } else if (frame.event === "native.speech") {
      if (frame.local) this.speaking = !!frame.speaking && this.mayTalk && !this.muted && !this.deafened && !this.pushMuted && !this.test;
      else if (typeof frame.user === "number" && frame.user !== this.native.user) {
        this.remote = this.remote.filter((user) => user !== frame.user);
        if (frame.speaking) this.remote.push(frame.user);
      }
      this.notifySpeakers();
    }
  }

  private configure(): void {
    this.test?.configure(this.prefs, this.pttHeld, !this.pushMuted);
    if (this.native) {
      const { inputId, outputId, transmit, sensitivity, autoSensitivity, voiceReleaseMs, pttReleaseMs, noiseSuppression, echoCancellation, autoGainControl, outputVolume, userVolume, mutedUsers } = this.prefs;
      this.native.link.configure({ op: "local.config", ...this.screens.soundSettings(), channelId: this.native.channelId,
        muted: this.muted || !!this.test, deafened: this.deafened, mayTalk: this.mayTalk,
        held: this.pttHeld, pushMuted: this.pushMuted, transmit, sensitivity, autoSensitivity,
        voiceReleaseMs, pttReleaseMs, noiseSuppression, echoCancellation, autoGainControl, outputVolume, userVolume, mutedUsers,
        debug: this.prefs.developerStats }, inputId, outputId);
      if (this.muted || this.deafened || !this.mayTalk || this.test || this.pushMuted) this.local(false);
      return;
    }
  }

  setTalkKey(held: boolean): void {
    this.pttHeld = held;
    this.configure();
  }

  setMuteKey(held: boolean): void {
    this.pushMuted = held;
    this.configure();
  }

  setTest(test?: Gate): void {
    if (test) this.prefs = loadVoicePrefs();
    this.test = test;
    this.configure();
  }

  async applyPrefs(next: VoicePrefs): Promise<void> {
    this.prefs = next;
    this.configure();
  }

  setAudioState(muted: boolean, deafened: boolean): void {
    this.muted = muted;
    this.deafened = deafened;
    this.configure();
  }

  setMayTalk(mayTalk: boolean): void {
    if (this.mayTalk === mayTalk) return;
    this.mayTalk = mayTalk;
    this.configure();
  }

  /** Starts sharing the screen, or switches what is shared. Resolves null when the system's picker was closed. */
  async startShare(choice: ShareChoice): Promise<ShareInfo | null> {
    if (this.native) {
      const native = this.native;
      const info = await native.share.start(choice, () => {
        if (this.native === native) this.events.share(null, "The screen or window is no longer available.");
      });
      if (this.native === native && info) this.events.share(info);
      return info;
    }
    throw new Error("Join a voice channel first.");
  }

  async stopShare(): Promise<void> {
    if (this.native) {
      await this.native.share.stop();
      this.events.share(null);
      return;
    }
  }

  preview(element: HTMLVideoElement): (() => void) | undefined {
    return this.native?.share.attach(0, element);
  }

  async leave(): Promise<void> {
    const old = this.native;
    this.native = undefined;
    old?.link.local({ op: "local.leave" });
    this.totals = null;
    this.screens.clear();
    this.remote = [];
    this.speaking = this.pttHeld = false;
    this.events.speaking([], false);
    this.events.shares([]);
    this.events.share(null);
    this.events.secured(false);
    this.events.status("off");
    await old?.share.stop().catch(() => undefined);
  }
}
