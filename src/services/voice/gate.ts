// The gate the microphone is sent through: voice activation and push-to-talk
// open and shut it. It sits in the audio path as a LiveKit track processor,
// microphone -> [RNNoise] -> level meter -> gain -> what is sent, so shutting
// it is a gain of nought rather than switching the track off. (Switching the
// track off and on left Chromium sending silence after reopening, with echo
// cancellation off.) LiveKit rebuilds it around a new track when the
// microphone changes or is reopened with other capture settings.
//
// With background-noise removal on, RNNoise (services/voice/rnnoise.ts) is
// put between the microphone and both the meter and the gain, so voice
// activation hears the cleaned voice. If it cannot run, or turns out to give
// only silence, the microphone is wired straight through again and the owner
// is told, so it can ask the browser for its own noise suppression.

import { rmsOf } from "./levels";
import { createRnnoiseNode, prepareRnnoise, rnnoiseFailed } from "./rnnoise";

export const GATE_NAME = "invid-voice-gate";

/** How often, and for how long at most, RNNoise's output is checked for the silence of a worklet that failed to start. */
const PROBE_EVERY_MS = 250;
const PROBE_SILENT_MS = 1500;
/** A microphone level this loud before RNNoise must leave something after it. */
const PROBE_LOUD = 1e-3;

interface GateOptions {
  track: MediaStreamTrack;
  audioContext: AudioContext;
}

type Denoiser = AudioWorkletNode & { destroy(): void };

export class Gate {
  readonly name = GATE_NAME;
  processedTrack?: MediaStreamTrack;
  private context?: AudioContext;
  private track?: MediaStreamTrack;
  private source?: MediaStreamAudioSourceNode;
  private denoiser?: Denoiser;
  private analyser?: AnalyserNode;
  private gain?: GainNode;
  private destination?: MediaStreamAudioDestinationNode;
  private readonly samples = new Float32Array(new ArrayBuffer(1024 * 4));
  private isOpen = false;
  /** Bumped on every rebuild of the microphone's end of the graph; a slower rebuild that lost the race stops. */
  private builds = 0;
  private probe?: { timer: ReturnType<typeof setInterval>; raw: AnalyserNode };

  /**
   * @param denoise Whether RNNoise is to clean the microphone.
   * @param onDenoiseFailed Called when RNNoise was wanted but could not run; the microphone then goes through uncleaned.
   */
  constructor(
    private denoise = false,
    private readonly onDenoiseFailed: () => void = () => undefined,
  ) {}

  async init({ track, audioContext }: GateOptions): Promise<void> {
    this.context = audioContext;
    this.analyser = audioContext.createAnalyser();
    this.analyser.fftSize = this.samples.length;
    this.gain = audioContext.createGain();
    this.gain.gain.value = 0;
    this.isOpen = false;
    this.destination = audioContext.createMediaStreamDestination();
    this.destination.channelCount = 1;
    this.gain.connect(this.destination);
    this.processedTrack = this.destination.stream.getAudioTracks()[0];
    await this.listen(track);
  }

  /** The microphone changed or was reopened: the meter and the gate move to the new track, what is sent stays. */
  async restart({ track, audioContext }: GateOptions): Promise<void> {
    if (audioContext && audioContext !== this.context) {
      // Nodes cannot move between contexts: built again in the new one.
      await this.destroy();
      await this.init({ track, audioContext });
      return;
    }
    await this.listen(track);
  }

  /** Turns RNNoise on or off for the current microphone, at once. */
  async setDenoise(on: boolean): Promise<void> {
    if (on === this.denoise) return;
    this.denoise = on;
    if (this.track) await this.listen(this.track);
  }

  private async listen(track: MediaStreamTrack): Promise<void> {
    const build = ++this.builds;
    this.track = track;
    const context = this.context;
    if (!context || !this.analyser || !this.gain) return;
    let denoiser: Denoiser | null = null;
    if (this.denoise) {
      const ok = await prepareRnnoise(context);
      if (build !== this.builds || context !== this.context) return;
      denoiser = ok ? createRnnoiseNode(context) : null;
      if (!denoiser) this.denoiseFailed();
    }
    this.unwire();
    this.source = context.createMediaStreamSource(new MediaStream([track]));
    let head: AudioNode = this.source;
    if (denoiser) {
      this.source.connect(denoiser);
      this.denoiser = denoiser;
      head = denoiser;
      this.watch(build);
    }
    head.connect(this.analyser);
    head.connect(this.gain);
  }

  /**
   * RNNoise's worklet loads its wasm on its own, and when that fails it says
   * nothing and gives out silence. While the microphone carries sound and
   * RNNoise gives back none at all, it is taken out of the path.
   */
  private watch(build: number): void {
    const context = this.context;
    if (!context || !this.source || !this.analyser) return;
    const raw = context.createAnalyser();
    raw.fftSize = 512;
    this.source.connect(raw);
    const before = new Float32Array(new ArrayBuffer(raw.fftSize * 4));
    const after = new Float32Array(new ArrayBuffer(this.analyser.fftSize * 4));
    let silentFor = 0;
    const timer = setInterval(() => {
      if (build !== this.builds || !this.analyser) return this.stopProbe();
      if (context.state !== "running") return;
      if (rmsOf(raw, before) < PROBE_LOUD) return;
      this.analyser.getFloatTimeDomainData(after);
      if (after.some((sample) => sample !== 0)) return this.stopProbe();
      silentFor += PROBE_EVERY_MS;
      if (silentFor < PROBE_SILENT_MS) return;
      rnnoiseFailed("its worklet gave only silence");
      this.denoiseFailed();
      if (this.track) void this.listen(this.track);
    }, PROBE_EVERY_MS);
    this.probe = { timer, raw };
  }

  private stopProbe(): void {
    if (!this.probe) return;
    clearInterval(this.probe.timer);
    try {
      this.probe.raw.disconnect();
    } catch {
      // Already gone with its context.
    }
    this.probe = undefined;
  }

  private denoiseFailed(): void {
    if (!this.denoise) return;
    this.denoise = false;
    this.onDenoiseFailed();
  }

  /** Takes the microphone's end of the graph apart, leaving the gain and what is sent. */
  private unwire(): void {
    this.stopProbe();
    try {
      this.source?.disconnect();
      this.denoiser?.disconnect();
    } catch {
      // The audio context may already be closed.
    }
    this.denoiser?.destroy();
    this.source = this.denoiser = undefined;
  }

  /** The microphone's level right now, after noise removal and before the gate. */
  level(): number {
    return this.analyser ? rmsOf(this.analyser, this.samples) : 0;
  }

  /** Opens or shuts what is sent, over a few milliseconds so it does not click. */
  setOpen(open: boolean): void {
    if (open === this.isOpen || !this.gain || !this.context) return;
    this.isOpen = open;
    this.gain.gain.setTargetAtTime(open ? 1 : 0, this.context.currentTime, 0.004);
  }

  async destroy(): Promise<void> {
    this.builds += 1;
    this.unwire();
    try {
      this.gain?.disconnect();
    } catch {
      // The audio context may already be closed.
    }
    this.processedTrack?.stop();
    this.context = this.track = this.analyser = this.gain = this.destination = this.processedTrack = undefined;
  }
}
