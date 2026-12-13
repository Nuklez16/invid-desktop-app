// The sound of a natively captured screen share, played into the stream that
// is sent (services/voice/capture.ts). The page posts each packet as one array
// per channel at the context's rate; this queues them and plays them out,
// mono to both sides. A short cushion is built before playing, and after
// running dry, so the packets' uneven arrival is not heard as crackle; too
// much queued (the page stalled) drops the oldest, so the sound stays close
// to the picture.

export {};

declare const sampleRate: number;
declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}
declare function registerProcessor(name: string, processor: new () => AudioWorkletProcessor): void;

const CUSHION = sampleRate * 0.04;
const MOST = sampleRate * 0.25;

class ShareAudio extends AudioWorkletProcessor {
  private readonly queue: Float32Array[][] = [];
  /** Frames read from the queue's first packet. */
  private offset = 0;
  private queued = 0;
  private playing = false;

  constructor() {
    super();
    this.port.onmessage = (event: MessageEvent<Float32Array[]>) => {
      const planes = event.data;
      if (!planes.length || !planes[0].length) return;
      this.queue.push(planes);
      this.queued += planes[0].length;
      while (this.queued > MOST && this.queue.length > 1) {
        this.queued -= this.queue[0][0].length - this.offset;
        this.queue.shift();
        this.offset = 0;
      }
    };
  }

  process(_inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const output = outputs[0];
    const frames = output[0].length;
    if (!this.playing && this.queued >= CUSHION) this.playing = true;
    if (!this.playing) return true;
    let written = 0;
    while (written < frames && this.queue.length) {
      const planes = this.queue[0];
      const count = Math.min(frames - written, planes[0].length - this.offset);
      output.forEach((channel, index) => {
        channel.set(planes[Math.min(index, planes.length - 1)].subarray(this.offset, this.offset + count), written);
      });
      written += count;
      this.offset += count;
      this.queued -= count;
      if (this.offset >= planes[0].length) {
        this.queue.shift();
        this.offset = 0;
      }
    }
    if (written < frames) this.playing = false;
    return true;
  }
}

registerProcessor("invid-share-audio", ShareAudio);
