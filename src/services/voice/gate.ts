// The gate the microphone is sent through: voice activation and push-to-talk
// open and shut it. It sits in the audio path as a LiveKit track processor,
// microphone -> level meter -> gain -> what is sent, so shutting it is a gain
// of nought rather than switching the track off. (Switching the track off and
// on left Chromium sending silence after reopening, with echo cancellation
// off.) LiveKit rebuilds it around a new track when the microphone changes.

import { rmsOf } from "./levels";

export const GATE_NAME = "invid-voice-gate";

interface GateOptions {
  track: MediaStreamTrack;
  audioContext: AudioContext;
}

export class Gate {
  readonly name = GATE_NAME;
  processedTrack?: MediaStreamTrack;
  private context?: AudioContext;
  private source?: MediaStreamAudioSourceNode;
  private analyser?: AnalyserNode;
  private gain?: GainNode;
  private destination?: MediaStreamAudioDestinationNode;
  private readonly samples = new Float32Array(new ArrayBuffer(1024 * 4));
  private isOpen = false;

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
    this.listen(track);
  }

  /** The microphone changed: the meter and the gate move to the new track, what is sent stays. */
  async restart({ track }: GateOptions): Promise<void> {
    this.listen(track);
  }

  private listen(track: MediaStreamTrack): void {
    this.source?.disconnect();
    if (!this.context || !this.analyser || !this.gain) return;
    this.source = this.context.createMediaStreamSource(new MediaStream([track]));
    this.source.connect(this.analyser);
    this.source.connect(this.gain);
  }

  /** The microphone's level right now, before the gate. */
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
    try {
      this.source?.disconnect();
      this.gain?.disconnect();
    } catch {
      // The audio context may already be closed.
    }
    this.processedTrack?.stop();
    this.source = this.analyser = this.gain = this.destination = this.processedTrack = undefined;
  }
}
