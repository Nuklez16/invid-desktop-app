import { Activation, type ActivationConfig } from "./activation";

declare const sampleRate: number;
declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}
declare function registerProcessor(name: string, processor: new () => AudioWorkletProcessor): void;

class MicrophoneGate extends AudioWorkletProcessor {
  private readonly gate = new Activation(sampleRate);
  private readonly state = { speaking: false, open: false, revision: -1, level: 0 };
  private revision = -1;
  private meter = false;
  private stopped = false;
  private frames = 0;

  constructor() {
    super();
    this.port.onmessage = ({ data }: MessageEvent<ActivationConfig & { revision: number; meter: boolean }>) => {
      if (!data) {
        this.stopped = true;
        return;
      }
      if (data.revision < this.revision) return;
      this.revision = data.revision;
      this.meter = data.meter;
      this.gate.configure(data);
    };
  }

  process(inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    if (this.stopped) return false;
    const output = outputs[0]?.[0];
    this.gate.process(inputs[0][0], output);
    const state = this.state;
    if (state.speaking !== this.gate.speaking || state.revision !== this.revision ||
        (this.meter && (state.open !== this.gate.open || (this.frames += output.length) >= sampleRate / 25))) {
      state.revision = this.revision;
      state.open = this.gate.open;
      state.speaking = this.gate.speaking;
      if (this.meter) state.level = this.gate.level;
      this.frames = 0;
      this.port.postMessage(state);
    }
    // Keep processing across silent input and the gap before publication.
    return true;
  }
}

registerProcessor("invid-gate", MicrophoneGate);
