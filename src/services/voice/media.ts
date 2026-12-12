// Voice and screen share media for one channel, on LiveKit. The server hands
// out a token for the channel's room (services/voice/client.ts); this file
// owns the microphone, what is heard, and screen shares.
//
// livekit-client is loaded when a channel is first joined, so the messaging
// screens do not carry it.
//
// Media is end-to-end encrypted with LiveKit's frame encryption (AES-256-GCM
// in a worker). The keys come from the channel's voice epochs
// (services/voice/keys.ts); the microphone stays closed until the first one.

import type { BaseKeyProvider, LocalAudioTrack, LocalTrack, LocalTrackPublication, RemoteParticipant, RemoteTrack, RemoteTrackPublication, Room } from "livekit-client";
import { loadVoicePrefs, type VoicePrefs } from "./bookmarks";
import { Gate } from "./gate";
import { decibels, Levels, THRESHOLD, type Voices } from "./levels";
import { prepareRnnoise, RNNOISE_SAMPLE_RATE, rnnoiseReady } from "./rnnoise";

/** How long voice activation keeps the microphone open after the level drops, to bridge the gaps between words. */
const VOICE_HOLD_MS = 350;
/** How long the talking indicator stays on after the level drops while the microphone is held open. */
const TALK_HOLD_MS = 220;

/** The most a screen share is captured and sent at. */
export const SCREEN_SHARE = { width: 1920, height: 1080, frameRate: 30, maxBitrate: 4_000_000 };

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
}

export type MediaStatus = "off" | "connecting" | "on" | "reconnecting" | "failed";

/** Why a channel can't be joined here. */
export const NO_VOICE_ENCRYPTION = "Your system can't encrypt voice, so it can't join.";

/** LiveKit's key provider, given the channel's voice keys by epoch. */
interface VoiceKeyProvider extends BaseKeyProvider {
  use(key: Uint8Array, index: number): Promise<void>;
}

function voiceKeyProvider(Base: typeof BaseKeyProvider): VoiceKeyProvider {
  return new (class extends Base {
    constructor() {
      // One key for everyone in the channel, never ratcheted: a new epoch replaces it.
      super({ sharedKey: true, ratchetWindowSize: 0, failureTolerance: -1, keySize: 256 });
    }

    async use(key: Uint8Array, index: number): Promise<void> {
      // LiveKit derives its AES-256-GCM frame key from this with HKDF.
      const material = await crypto.subtle.importKey("raw", key as Uint8Array<ArrayBuffer>, "HKDF", false, ["deriveBits", "deriveKey"]);
      this.onSetEncryptionKey(material, undefined, index);
    }
  })();
}

/** Someone's screen in the channel. Attach it to a <video> to watch. */
export interface ScreenShare {
  userId: number;
  username: string;
  /** Whether this person has silenced the share's sound for themselves. */
  muted: boolean;
  attach(element: HTMLVideoElement): () => void;
}

/** Something heard from the channel: a person's voice, or the sound of their screen share. */
interface Heard {
  element: HTMLMediaElement;
  userId: number;
  stream: boolean;
}

export interface MediaEvents {
  status(status: MediaStatus, detail?: string): void;
  /** Ids of the people talking right now. */
  speaking(ids: number[]): void;
  shares(shares: ScreenShare[]): void;
  /** Whether this app is sharing its screen. */
  sharing(on: boolean): void;
  /** The microphone could not be opened; the person is left muted. */
  micUnavailable(reason: string): void;
  /** Whether a voice key is in place, so media is encrypted and the microphone may open. */
  secured(on: boolean): void;
}

export interface JoinOptions {
  /** ws:// or wss:// address LiveKit's signalling is reached on. */
  url: string;
  token: string;
  bitrate: number;
  muted: boolean;
  deafened: boolean;
  /** False while an admin has muted this person on the server. */
  mayTalk: boolean;
}

const micReason = (failure: unknown) => {
  const name = (failure as DOMException)?.name;
  if (name === "NotAllowedError") return "Microphone access was refused. Allow it for Invid Desktop in your system settings.";
  if (name === "NotFoundError") return "No microphone was found.";
  return "The microphone could not be opened.";
};

export class Media {
  private room?: Room;
  /** Remote audio being played, so deafen and the output device reach it. */
  private readonly audio = new Map<string, Heard>();
  private readonly screens = new Map<string, Omit<ScreenShare, "muted">>();
  /** People whose screen share sound is silenced here, until the app closes. */
  private readonly quietStreams = new Set<number>();
  private allStreamsQuiet = false;
  private prefs: VoicePrefs = loadVoicePrefs();
  /** What the microphone is sent through, and the audio context it runs in. */
  private gateNode?: Gate;
  private context?: AudioContext;
  private installing = false;
  /** The gate could not be put on the microphone, so RNNoise is not in its path. */
  private gateFailed = false;
  private pttHeld = false;
  private pttReleasedAt = -Infinity;
  private pushMuted = false;
  private voiceAt = -Infinity;
  private loudAt = -Infinity;
  private deafened = false;
  private muted = false;
  private mayTalk = true;
  /** Bumped on every join and leave; a slow join that lost the race stops. */
  private generation = 0;
  private keyProvider?: VoiceKeyProvider;
  /** The newest voice key, kept until the key provider exists. */
  private pendingKey?: { key: Uint8Array; index: number };
  private secured = false;

  private readonly levels = new Levels();
  /** What the microphone is to be encoded at, in bits a second. */
  private bitrate = 0;

  constructor(private readonly events: MediaEvents) {}

  /** Whether this system can encrypt voice frames (insertable streams or RTCRtpScriptTransform). */
  async canEncrypt(): Promise<boolean> {
    try {
      const { isE2EESupported } = await import("livekit-client");
      return isE2EESupported();
    } catch {
      return false;
    }
  }

  /** Uses a voice epoch's key from now on, for sending and to read frames marked with its index. */
  async setKey(key: Uint8Array, index: number): Promise<void> {
    const provider = this.keyProvider;
    if (!provider) {
      this.pendingKey = { key, index };
      return;
    }
    await provider.use(key, index);
    if (!this.secured && this.keyProvider === provider) {
      this.secured = true;
      this.events.secured(true);
      await this.applyMicrophone();
    }
  }
  async join(options: JoinOptions): Promise<void> {
    await this.leave();
    const generation = ++this.generation;
    this.events.status("connecting");
    const prefs = (this.prefs = loadVoicePrefs());
    this.muted = options.muted;
    this.deafened = options.deafened;
    this.mayTalk = options.mayTalk;
    this.bitrate = options.bitrate;

    try {
      const { Room, RoomEvent, Track, BaseKeyProvider, isE2EESupported } = await import("livekit-client");
      if (generation !== this.generation) return;
      // There is no unencrypted voice: without frame encryption, no joining.
      if (!isE2EESupported()) throw new Error(NO_VOICE_ENCRYPTION);
      const { default: E2eeWorker } = await import("livekit-client/e2ee-worker?worker");
      if (generation !== this.generation) return;
      const keyProvider = voiceKeyProvider(BaseKeyProvider);
      this.keyProvider = keyProvider;
      const room = new Room({
        encryption: { keyProvider, worker: new E2eeWorker() },
        adaptiveStream: true,
        dynacast: true,
        audioCaptureDefaults: this.captureOptions(prefs),
        audioOutput: { deviceId: prefs.outputId || undefined },
        publishDefaults: {
          audioPreset: { maxBitrate: options.bitrate },
          dtx: true,
          red: true,
          screenShareEncoding: { maxBitrate: SCREEN_SHARE.maxBitrate, maxFramerate: SCREEN_SHARE.frameRate },
          screenShareSimulcastLayers: [],
        },
      });
      this.room = room;

      // Talking is measured here from each microphone track, so the indicator
      // follows the voice at once. LiveKit's own report, which arrives from the
      // server a few times a second, is the fallback.
      const voices = () => {
        const found: Voices = new Map();
        for (const who of room.remoteParticipants.values()) {
          const track = who.getTrackPublication(Track.Source.Microphone)?.track?.mediaStreamTrack;
          const id = Number(who.identity);
          if (track && Number.isFinite(id)) found.set(id, track);
        }
        return found;
      };
      this.context = openContext();
      // Fetched while connecting, so the microphone opens knowing whether
      // RNNoise or the browser removes background noise.
      const denoiseReady = this.context && prefs.noiseSuppression ? prepareRnnoise(this.context) : Promise.resolve(false);
      const measured = this.levels.start(voices, (ids) => this.events.speaking(ids), {
        id: () => Number(room.localParticipant.identity),
        gate: (now) => this.gate(now),
      });
      const talkers = () => {
        if (!measured) this.events.speaking(room.activeSpeakers.map((who) => Number(who.identity)).filter(Number.isFinite));
      };
      const key = (publication: RemoteTrackPublication, who: RemoteParticipant) => `${who.identity}:${publication.trackSid}`;
      room
        .on(RoomEvent.ActiveSpeakersChanged, talkers)
        .on(RoomEvent.TrackSubscribed, (track: RemoteTrack, publication, who) => {
          if (track.kind === Track.Kind.Audio) {
            const heard = { element: track.attach(), userId: Number(who.identity), stream: publication.source === Track.Source.ScreenShareAudio };
            this.audio.set(key(publication, who), heard);
            this.applyHeard(heard);
          } else if (publication.source === Track.Source.ScreenShare) {
            this.screens.set(key(publication, who), {
              userId: Number(who.identity),
              username: who.name || "Someone",
              attach: (element) => {
                track.attach(element);
                return () => void track.detach(element);
              },
            });
            this.emitShares();
          }
        })
        .on(RoomEvent.TrackUnsubscribed, (track: RemoteTrack, publication, who) => {
          track.detach().forEach((element) => element.remove());
          this.audio.delete(key(publication, who));
          if (this.screens.delete(key(publication, who))) this.emitShares();
        })
        .on(RoomEvent.LocalTrackUnpublished, (publication: LocalTrackPublication) => {
          // The system's own "Stop sharing" button ends a share from outside the app.
          if (publication.source === Track.Source.ScreenShare) this.events.sharing(false);
        })
        .on(RoomEvent.Reconnecting, () => this.events.status("reconnecting"))
        .on(RoomEvent.Reconnected, () => this.events.status("on"))
        .on(RoomEvent.Disconnected, () => {
          if (this.room !== room) return;
          this.clear();
          this.events.status("off");
        });

      await room.setE2EEEnabled(true);
      const pending = this.pendingKey;
      this.pendingKey = undefined;
      if (pending) await this.setKey(pending.key, pending.index);
      await room.connect(options.url, options.token);
      if (generation !== this.generation) {
        void room.disconnect();
        return;
      }
      await room.startAudio().catch(() => undefined);
      this.events.status("on");
      await denoiseReady;
      if (generation !== this.generation) return;
      room.options.audioCaptureDefaults = { ...room.options.audioCaptureDefaults, ...this.captureOptions(this.prefs) };
      await this.applyMicrophone();
    } catch (failure) {
      if (generation !== this.generation) return;
      this.clear();
      this.events.status("failed", failure instanceof Error ? failure.message : "Voice could not connect.");
    }
  }

  private emitShares(): void {
    this.events.shares([...this.screens.values()].map((share) => ({ ...share, muted: this.allStreamsQuiet || this.quietStreams.has(share.userId) })));
  }

  /** Sets one thing heard to the volume and silence the settings ask for. */
  private applyHeard({ element, userId, stream }: Heard): void {
    const own = this.prefs.userVolume[String(userId)] ?? 1;
    element.volume = Math.min(1, Math.max(0, this.prefs.outputVolume * own));
    element.muted = this.deafened
      || this.prefs.mutedUsers.includes(userId)
      || (stream && (this.allStreamsQuiet || this.quietStreams.has(userId)));
  }

  private applyAllHeard(): void {
    for (const heard of this.audio.values()) this.applyHeard(heard);
  }

  /** Silences or restores the sound of one person's screen share, for this person only. */
  setStreamMuted(userId: number, muted: boolean): void {
    if (muted) this.quietStreams.add(userId);
    else this.quietStreams.delete(userId);
    this.applyAllHeard();
    this.emitShares();
  }

  /** Silences or restores the sound of every screen share. Resolves the new state. */
  toggleStreamsMuted(): boolean {
    this.allStreamsQuiet = !this.allStreamsQuiet;
    if (!this.allStreamsQuiet) this.quietStreams.clear();
    this.applyAllHeard();
    this.emitShares();
    return this.allStreamsQuiet;
  }

  /** Puts the gate on the microphone track once there is one and audio can run. */
  private async installGate(): Promise<void> {
    const track = this.microphone() as LocalAudioTrack | undefined;
    const context = this.context;
    if (!track || !context || this.installing) return;
    if (context.state !== "running") {
      // Created before a click in some cases; it can only run after one.
      // Until then the microphone is sent ungated rather than not at all.
      void context.resume().catch(() => undefined);
      return;
    }
    this.installing = true;
    const denoise = this.denoising(this.prefs);
    try {
      const gate = new Gate(denoise, () => this.denoiseFailed());
      await track.setAudioContext(context);
      await track.setProcessor(gate as unknown as Parameters<LocalAudioTrack["setProcessor"]>[0]);
      this.gateNode = gate;
    } catch {
      // Left ungated: heard all the time, which beats not being heard. The
      // browser removes background noise then, as RNNoise is not in the path.
      if (denoise) {
        this.gateFailed = true;
        await this.recapture();
      }
    } finally {
      this.installing = false;
    }
  }

  /** Whether RNNoise, in the gate, removes background noise rather than the browser. */
  private denoising(prefs: VoicePrefs): boolean {
    return prefs.noiseSuppression && !this.gateFailed && rnnoiseReady(this.context);
  }

  /** How the microphone is to be captured. The browser's noise suppression is off while RNNoise does the job, so it is not done twice. */
  private captureOptions(prefs: VoicePrefs) {
    return {
      deviceId: prefs.inputId || undefined,
      echoCancellation: prefs.echoCancellation,
      noiseSuppression: prefs.noiseSuppression && !this.denoising(prefs),
      autoGainControl: prefs.autoGainControl,
    };
  }

  /** Reopens the microphone with the capture options the settings ask for now. */
  private async recapture(): Promise<void> {
    const room = this.room;
    if (!room) return;
    const options = this.captureOptions(this.prefs);
    room.options.audioCaptureDefaults = { ...room.options.audioCaptureDefaults, ...options };
    await (this.microphone() as LocalAudioTrack | undefined)?.restartTrack(options).catch(() => undefined);
  }

  /** RNNoise could not run: the browser's own noise suppression takes over. */
  private denoiseFailed(): void {
    if (this.prefs.noiseSuppression) void this.recapture();
  }

  /**
   * Decides, from the microphone's level, whether it transmits right now, and
   * opens or shuts the gate. Returns whether the person counts as talking.
   */
  private gate(now: number): boolean {
    const track = this.microphone();
    if (!track || track.isMuted) return false;
    const gate = this.gateNode;
    if (!gate || track.getProcessor() !== (gate as unknown)) {
      void this.installGate();
      return false;
    }
    const rms = gate.level();
    const { transmit, sensitivity, pttReleaseMs } = this.prefs;
    if (rms > THRESHOLD) this.loudAt = now;
    let open: boolean;
    if (transmit === "continuous") open = true;
    else if (transmit === "ptt") open = this.pttHeld || now - this.pttReleasedAt < pttReleaseMs;
    else {
      if (decibels(rms) >= sensitivity) this.voiceAt = now;
      open = now - this.voiceAt < VOICE_HOLD_MS;
    }
    if (this.pushMuted) open = false;
    gate.setOpen(open);
    return open && (transmit === "voice" || now - this.loudAt < TALK_HOLD_MS);
  }

  /** The push-to-talk key went down or up. */
  setTalkKey(held: boolean): void {
    if (this.pttHeld && !held) this.pttReleasedAt = performance.now();
    this.pttHeld = held;
  }

  /** The push-to-mute key went down or up. */
  setMuteKey(held: boolean): void {
    this.pushMuted = held;
  }

  /** Takes up changed settings in the current channel, reopening the microphone if how it is captured changed. */
  async applyPrefs(next: VoicePrefs): Promise<void> {
    const before = this.prefs;
    this.prefs = next;
    this.applyAllHeard();
    if (next.outputId !== before.outputId) await this.room?.switchActiveDevice("audiooutput", next.outputId || "default").catch(() => undefined);
    const capture = (prefs: VoicePrefs) => [prefs.inputId, prefs.noiseSuppression, prefs.echoCancellation, prefs.autoGainControl].join("|");
    if (capture(next) === capture(before)) return;
    if (!this.room) return;
    if (next.noiseSuppression && this.context) await prepareRnnoise(this.context);
    if (this.prefs !== next) return;
    // The gate changes its graph at once; reopening the microphone then
    // turns the browser's noise suppression off or on to match.
    await this.gateNode?.setDenoise(this.denoising(next));
    await this.recapture();
  }

  /** Opens or closes the microphone to match mute, deafen and a server mute. */
  private async applyMicrophone(): Promise<void> {
    const room = this.room;
    if (!room) return;
    // Nothing is sent before there is a key to encrypt it with.
    const open = this.secured && !this.muted && !this.deafened && this.mayTalk;
    try {
      await room.localParticipant.setMicrophoneEnabled(open);
    } catch (failure) {
      // Leaving the channel while the microphone opens is not a microphone fault.
      if (open && this.room === room) this.events.micUnavailable(micReason(failure));
      return;
    }
    // Not part of opening the microphone: a failure here must not mute the person.
    if (open) await this.applyBitrate().catch(() => undefined);
  }

  /** Holds the microphone's encoder to the channel's bitrate. */
  private async applyBitrate(): Promise<void> {
    const sender = this.microphone()?.sender;
    if (!sender || !this.bitrate) return;
    const parameters = sender.getParameters();
    if (!parameters.encodings?.length || parameters.encodings[0].maxBitrate === this.bitrate) return;
    parameters.encodings[0].maxBitrate = this.bitrate;
    await sender.setParameters(parameters).catch(() => undefined);
  }

  private microphone(): LocalTrack | undefined {
    return this.room?.localParticipant.getTrackPublications().find((publication) => publication.source === "microphone")?.track as LocalTrack | undefined;
  }

  /** The channel's voice quality changed while the person is in it. */
  async setBitrate(bitrate: number): Promise<void> {
    this.bitrate = bitrate;
    await this.applyBitrate();
  }

  /**
   * Running totals for this app's media connection, from WebRTC's own
   * statistics: everything sent and received in the channel, voice and
   * screen shares alike. Null when not in a channel.
   */
  async counters(): Promise<MediaCounters | null> {
    const room = this.room;
    if (!room || room.state !== "connected") return null;
    const totals: MediaCounters = { bytesSent: 0, bytesReceived: 0, packetsSent: 0, packetsReceived: 0, lostSent: 0, lostReceived: 0, voiceBitrate: 0 };
    const microphone = this.microphone();
    const read = async (track: { getRTCStatsReport(): Promise<RTCStatsReport | undefined> } | undefined) => {
      const report = await track?.getRTCStatsReport().catch(() => undefined);
      report?.forEach((entry: Record<string, unknown>) => {
        const number = (key: string) => (typeof entry[key] === "number" ? (entry[key] as number) : 0);
        if (entry.type === "outbound-rtp") {
          totals.bytesSent += number("bytesSent");
          totals.packetsSent += number("packetsSent");
        } else if (entry.type === "remote-inbound-rtp") {
          totals.lostSent += Math.max(0, number("packetsLost"));
        } else if (entry.type === "inbound-rtp") {
          totals.bytesReceived += number("bytesReceived");
          totals.packetsReceived += number("packetsReceived");
          totals.lostReceived += Math.max(0, number("packetsLost"));
        }
      });
    };
    const tracks: Promise<void>[] = [];
    for (const publication of room.localParticipant.getTrackPublications()) tracks.push(read(publication.track));
    for (const who of room.remoteParticipants.values()) {
      for (const publication of who.getTrackPublications()) tracks.push(read(publication.track));
    }
    await Promise.all(tracks);
    // The limit the encoder is actually held to, read back from it. What it
    // spends moment to moment is lower: it rests in silence.
    if (microphone && !microphone.isMuted) totals.voiceBitrate = microphone.sender?.getParameters().encodings?.[0]?.maxBitrate ?? this.bitrate;
    return totals;
  }

  async setMuted(muted: boolean): Promise<void> {
    this.muted = muted;
    await this.applyMicrophone();
  }

  /** Deafened people hear nothing and are not heard, as in TeamSpeak. */
  async setDeafened(deafened: boolean): Promise<void> {
    this.deafened = deafened;
    this.applyAllHeard();
    await this.applyMicrophone();
  }

  async setMayTalk(mayTalk: boolean): Promise<void> {
    this.mayTalk = mayTalk;
    await this.applyMicrophone();
  }

  /** Starts or stops sharing the screen. Resolves whether it is now shared. */
  async setSharing(on: boolean): Promise<boolean> {
    const room = this.room;
    if (!room) return false;
    if (!on) {
      await room.localParticipant.setScreenShareEnabled(false);
      this.events.sharing(false);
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
    const sharing = Boolean(publication);
    this.events.sharing(sharing);
    return sharing;
  }

  private clear(): void {
    for (const { element } of this.audio.values()) {
      element.pause();
      element.remove();
    }
    this.audio.clear();
    this.screens.clear();
    this.levels.stop();
    this.gateNode = undefined;
    this.gateFailed = false;
    void this.context?.close().catch(() => undefined);
    this.context = undefined;
    this.pttHeld = false;
    this.pushMuted = false;
    this.room = undefined;
    this.keyProvider = undefined;
    this.pendingKey = undefined;
    if (this.secured) {
      this.secured = false;
      this.events.secured(false);
    }
    this.events.speaking([]);
    this.events.shares([]);
    this.events.sharing(false);
  }

  async leave(): Promise<void> {
    this.generation += 1;
    const room = this.room;
    this.clear();
    this.events.status("off");
    await room?.disconnect().catch(() => undefined);
  }
}

/** The audio context the microphone is processed in, at the rate RNNoise needs. Undefined without Web Audio. */
function openContext(): AudioContext | undefined {
  try {
    return new AudioContext({ latencyHint: "interactive", sampleRate: RNNOISE_SAMPLE_RATE });
  } catch {
    try {
      // RNNoise is left out at another rate; the browser removes noise instead.
      return new AudioContext({ latencyHint: "interactive" });
    } catch {
      // Without Web Audio the microphone is sent as it is, always open.
      return undefined;
    }
  }
}
