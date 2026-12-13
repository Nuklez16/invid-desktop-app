import type { VoicePrefs } from "./prefs";

export const SPEAKING_MS = 150;
export const SPEECH_LEVEL = 0.01;

export type ActivationConfig = { autoSensitivity?: boolean } & Pick<VoicePrefs, "transmit" | "sensitivity" | "voiceReleaseMs" | "pttReleaseMs"> & {
  allowed: boolean;
  held: boolean;
};

/** Rolling energy and sample clocks. No audio is delayed or replayed. */
export class Activation {
  private readonly energy: Float64Array;
  private index = 0;
  private total = 0;
  private gain = 0;
  private high = false;
  private quiet = Infinity;
  private released = Infinity;
  private config?: ActivationConfig;
  private threshold = 0;
  private floor = 0;
  private minimum = Infinity;
  private windows = 0;
  private release = 0;
  private talkRelease = 0;
  private readonly visual: number;
  private readonly attack: number;
  private readonly decay: number;
  open = false;
  speaking = false;

  private readonly rate: number;

  constructor(rate: number) {
    this.rate = rate;
    this.energy = new Float64Array(Math.round(rate * 256 / 48000));
    this.visual = rate * SPEAKING_MS / 1000;
    this.attack = 1 / (rate * 0.0015);
    this.decay = 1 / (rate * 0.007);
  }

  configure(next: ActivationConfig): void {
    const old = this.config;
    if (!next.allowed || old?.transmit !== next.transmit || old?.autoSensitivity !== next.autoSensitivity) {
      this.reset();
      this.released = Infinity;
    } else if (old.allowed && old.held && !next.held) {
      this.released = 0;
    }
    this.config = next;
    const level = next.transmit === "voice" ? 10 ** (next.sensitivity / 20) : SPEECH_LEVEL;
    this.threshold = level * level * this.energy.length;
    this.release = next.voiceReleaseMs * this.rate / 1000;
    this.talkRelease = next.pttReleaseMs * this.rate / 1000;
  }

  private reset(): void {
    this.floor = this.windows = 0;
    this.minimum = Infinity;
    this.energy.fill(0);
    this.index = this.total = this.gain = 0;
    this.quiet = Infinity;
    this.open = this.high = this.speaking = false;
  }

  get level(): number {
    return Math.sqrt(Math.max(0, this.total) / this.energy.length);
  }

  // A remote meter has no output. Its input drives the same speech clock.
  process(input: Float32Array | undefined, output?: Float32Array): void {
    const config = this.config;
    if (!config?.allowed) {
      output?.fill(0);
      return;
    }
    const frames = output?.length ?? input?.length ?? 0;
    for (let i = 0; i < frames; i++) {
      if (config.transmit === "ptt" && !config.held && this.released++ >= this.talkRelease) {
        if (this.open) this.reset();
        this.released = Infinity;
        output?.fill(0, i);
        return;
      }
      const sample = input?.[i] ?? 0;
      const square = sample * sample;
      this.total += square - this.energy[this.index];
      this.energy[this.index] = square;
      if (++this.index === this.energy.length) this.index = 0;
      if (config.autoSensitivity && config.transmit === "voice" && this.index === 0) {
        this.minimum = Math.min(this.minimum, this.total);
        if (++this.windows * this.energy.length >= this.rate) {
          this.floor = Math.min(this.minimum * 4, this.energy.length * 0.001);
          this.minimum = Infinity;
          this.windows = 0;
        }
      }
      // Half energy is approximately 3 dB below the opening level.
      this.high = this.total > 0 && this.total >= Math.max(this.threshold, this.floor) * (this.high ? 0.5 : 1);
      this.quiet = this.high ? 0 : this.quiet + 1;
      this.open = config.transmit !== "voice" || this.quiet < this.release;
      this.speaking = this.open && this.quiet < this.visual;
      if (!output) continue;
      this.gain = this.open ? Math.min(1, this.gain + this.attack) : Math.max(0, this.gain - this.decay);
      output[i] = sample * this.gain;
    }
  }
}
