// Voice and screen share media for one channel, on LiveKit. The server hands
// out a token for the channel's room (services/voice/client.ts); this file
// owns the microphone, what is heard, and screen shares.
//
// livekit-client is loaded when a channel is first joined, so the messaging
// screens do not carry it.

import type { LocalTrack, LocalTrackPublication, RemoteParticipant, RemoteTrack, RemoteTrackPublication, Room } from "livekit-client";
import { loadVoicePrefs } from "./bookmarks";
import { Levels, type Voices } from "./levels";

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

/** Someone's screen in the channel. Attach it to a <video> to watch. */
export interface ScreenShare {
  userId: number;
  username: string;
  attach(element: HTMLVideoElement): () => void;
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
  private readonly audio = new Map<string, HTMLMediaElement>();
  private readonly screens = new Map<string, ScreenShare>();
  private deafened = false;
  private muted = false;
  private mayTalk = true;
  /** Bumped on every join and leave; a slow join that lost the race stops. */
  private generation = 0;

  private readonly levels = new Levels();
  /** What the microphone is to be encoded at, in bits a second. */
  private bitrate = 0;

  constructor(private readonly events: MediaEvents) {}

  async join(options: JoinOptions): Promise<void> {
    await this.leave();
    const generation = ++this.generation;
    this.events.status("connecting");
    const prefs = loadVoicePrefs();
    this.muted = options.muted;
    this.deafened = options.deafened;
    this.mayTalk = options.mayTalk;
    this.bitrate = options.bitrate;

    try {
      const { Room, RoomEvent, Track } = await import("livekit-client");
      if (generation !== this.generation) return;
      const room = new Room({
        adaptiveStream: true,
        dynacast: true,
        audioCaptureDefaults: {
          deviceId: prefs.inputId || undefined,
          echoCancellation: prefs.echoCancellation,
          noiseSuppression: prefs.noiseSuppression,
          autoGainControl: true,
        },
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
        for (const who of [room.localParticipant, ...room.remoteParticipants.values()]) {
          const track = who.getTrackPublication(Track.Source.Microphone)?.track?.mediaStreamTrack;
          const id = Number(who.identity);
          if (track && Number.isFinite(id)) found.set(id, track);
        }
        return found;
      };
      const measured = this.levels.start(voices, (ids) => this.events.speaking(ids));
      const talkers = () => {
        if (!measured) this.events.speaking(room.activeSpeakers.map((who) => Number(who.identity)).filter(Number.isFinite));
      };
      const key = (publication: RemoteTrackPublication, who: RemoteParticipant) => `${who.identity}:${publication.trackSid}`;
      room
        .on(RoomEvent.ActiveSpeakersChanged, talkers)
        .on(RoomEvent.TrackSubscribed, (track: RemoteTrack, publication, who) => {
          if (track.kind === Track.Kind.Audio) {
            const element = track.attach();
            element.muted = this.deafened;
            this.audio.set(key(publication, who), element);
          } else if (publication.source === Track.Source.ScreenShare) {
            this.screens.set(key(publication, who), {
              userId: Number(who.identity),
              username: who.name || "Someone",
              attach: (element) => {
                track.attach(element);
                return () => void track.detach(element);
              },
            });
            this.events.shares([...this.screens.values()]);
          }
        })
        .on(RoomEvent.TrackUnsubscribed, (track: RemoteTrack, publication, who) => {
          track.detach().forEach((element) => element.remove());
          this.audio.delete(key(publication, who));
          if (this.screens.delete(key(publication, who))) this.events.shares([...this.screens.values()]);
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

      await room.connect(options.url, options.token);
      if (generation !== this.generation) {
        void room.disconnect();
        return;
      }
      await room.startAudio().catch(() => undefined);
      this.events.status("on");
      await this.applyMicrophone();
    } catch (failure) {
      if (generation !== this.generation) return;
      this.clear();
      this.events.status("failed", failure instanceof Error ? failure.message : "Voice could not connect.");
    }
  }

  /** Opens or closes the microphone to match mute, deafen and a server mute. */
  private async applyMicrophone(): Promise<void> {
    const room = this.room;
    if (!room) return;
    const open = !this.muted && !this.deafened && this.mayTalk;
    try {
      await room.localParticipant.setMicrophoneEnabled(open);
      if (open) await this.applyBitrate();
    } catch (failure) {
      if (open) this.events.micUnavailable(micReason(failure));
    }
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
    for (const element of this.audio.values()) element.muted = deafened;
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

  /** Switches the microphone or speakers in the current channel. */
  async useDevice(kind: "audioinput" | "audiooutput", deviceId: string): Promise<void> {
    await this.room?.switchActiveDevice(kind, deviceId || "default").catch(() => undefined);
  }

  private clear(): void {
    for (const element of this.audio.values()) {
      element.pause();
      element.remove();
    }
    this.audio.clear();
    this.screens.clear();
    this.levels.stop();
    this.room = undefined;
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
