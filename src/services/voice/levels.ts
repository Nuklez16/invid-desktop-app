// Who is talking, measured in the app from the audio itself. LiveKit also
// reports active speakers, but from the server a few times a second and
// smoothed, which shows as a lag between a voice and its indicator.

/** A microphone track to watch, keyed by the person's id. */
export type Voices = Map<number, MediaStreamTrack>;

/** How often the levels are read. */
const INTERVAL_MS = 40;
/** RMS above which someone counts as talking: about -40 dBFS. */
const THRESHOLD = 0.01;
/** How long the indicator stays on after the level drops, to bridge the gaps between words. */
const HOLD_MS = 220;

interface Meter {
  track: MediaStreamTrack;
  source: MediaStreamAudioSourceNode;
  analyser: AnalyserNode;
  lastLoud: number;
}

export class Levels {
  private context: AudioContext | undefined;
  private timer: number | undefined;
  private readonly meters = new Map<number, Meter>();
  private readonly samples = new Float32Array(1024);
  private talking = "";

  /**
   * `voices` is asked on every tick, since tracks come and go as people join,
   * leave and mute. Returns false where the WebView cannot analyse audio.
   */
  start(voices: () => Voices, changed: (ids: number[]) => void): boolean {
    this.stop();
    try {
      this.context = new AudioContext({ latencyHint: "interactive" });
    } catch {
      return false;
    }
    const context = this.context;
    this.timer = window.setInterval(() => {
      // Created before a click in some cases; it can only run after one.
      if (context.state === "suspended") void context.resume().catch(() => undefined);
      const now = performance.now();
      const current = voices();
      for (const [id, meter] of this.meters) {
        if (current.get(id) !== meter.track) this.drop(id);
      }
      const ids: number[] = [];
      for (const [id, track] of current) {
        const meter = this.meters.get(id) ?? this.watch(context, id, track);
        if (track.enabled && !track.muted && track.readyState === "live") {
          meter.analyser.getFloatTimeDomainData(this.samples);
          let sum = 0;
          for (const sample of this.samples) sum += sample * sample;
          if (Math.sqrt(sum / this.samples.length) > THRESHOLD) meter.lastLoud = now;
        } else {
          meter.lastLoud = -Infinity;
        }
        if (now - meter.lastLoud < HOLD_MS) ids.push(id);
      }
      const key = ids.join(",");
      if (key !== this.talking) {
        this.talking = key;
        changed(ids);
      }
    }, INTERVAL_MS);
    return true;
  }

  private watch(context: AudioContext, id: number, track: MediaStreamTrack): Meter {
    const source = context.createMediaStreamSource(new MediaStream([track]));
    const analyser = context.createAnalyser();
    analyser.fftSize = this.samples.length;
    // Not connected onwards: this only listens, playback is the audio element's.
    source.connect(analyser);
    const meter = { track, source, analyser, lastLoud: -Infinity };
    this.meters.set(id, meter);
    return meter;
  }

  private drop(id: number): void {
    this.meters.get(id)?.source.disconnect();
    this.meters.delete(id);
  }

  stop(): void {
    if (this.timer !== undefined) window.clearInterval(this.timer);
    this.timer = undefined;
    for (const id of [...this.meters.keys()]) this.drop(id);
    void this.context?.close().catch(() => undefined);
    this.context = undefined;
    this.talking = "";
  }
}
