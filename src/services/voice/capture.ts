// Native screen capture: the app lists the screens and windows itself, with
// thumbnails, and captures the one picked (src-tauri). Frames and sound come
// to the page over a loopback WebSocket (captureWire.ts) and are turned here
// into the tracks a share sends: a MediaStreamTrackGenerator for the picture,
// an AudioWorklet (shareAudio.worklet.ts) for the sound.
//
// Without it (not the Windows app, or a WebView that can't generate tracks)
// a share goes through the system picker instead (screenShare.ts).

import { invoke, isTauri } from "@tauri-apps/api/core";
import { errorMessage } from "../../components/ui";
import workletUrl from "./shareAudio.worklet.ts?worker&url";
import { parseCaptureMessage, planarAt, thumbnailBytes, type CaptureMessage } from "./captureWire";

export interface CaptureSource {
  id: string;
  kind: "screen" | "window";
  name: string;
  /** e.g. "2560 × 1440 · Main", or a window's app. */
  detail: string;
  /** JPEG bytes. */
  thumbnail: Uint8Array | null;
}

export interface CaptureList {
  sources: CaptureSource[];
  /** Whether the system's sound can be shared. */
  audio: boolean;
}

export interface CaptureStart {
  source: string;
  /** The largest frame; the source is scaled to fit inside it. */
  width: number;
  height: number;
  fps: number;
  audio: boolean;
}

/** What starting a capture answers: where its frames stream from, their size, and whether sound comes too. */
interface Started {
  url: string;
  width: number;
  height: number;
  audio: boolean;
}

/**
 * Where capture comes from: the native commands in the app. In a browser the
 * tests can stand in for it with `window.__invidCapture`, a fake that answers
 * the same and may hand back its own socket; the app itself never reads it.
 */
export interface CaptureBackend {
  sources(): Promise<unknown>;
  start(options: CaptureStart): Promise<Started>;
  /** Stops the capture `start` answered with `url`; one that has since replaced it is left alone. */
  stop(url: string): Promise<void>;
  socket?(url: string): WebSocket;
}

const NATIVE: CaptureBackend = {
  sources: () => invoke("capture_sources"),
  start: (options) => invoke<Started>("capture_start", { ...options }),
  stop: (url) => invoke<void>("capture_stop", { url }),
};

interface Generator extends MediaStreamTrack {
  readonly writable: WritableStream<VideoFrame>;
}
type GeneratorClass = new (init: { kind: "video" }) => Generator;

const generatorClass = () => (globalThis as { MediaStreamTrackGenerator?: GeneratorClass }).MediaStreamTrackGenerator;

function backend(): CaptureBackend | null {
  if (isTauri()) return navigator.userAgent.includes("Windows") ? NATIVE : null;
  return (window as { __invidCapture?: CaptureBackend }).__invidCapture ?? null;
}

/** Whether screens and windows can be listed and captured here, rather than through the system picker. */
export function canCaptureNatively(): boolean {
  return Boolean(backend() && generatorClass() && typeof VideoFrame === "function" && typeof AudioWorkletNode === "function");
}

/** The screens and windows that can be shared. Rejects when capture is unavailable. */
export async function listCaptureSources(): Promise<CaptureList> {
  const capture = backend();
  if (!capture) throw new Error("Screen capture isn't available here.");
  let raw: unknown;
  try {
    raw = await capture.sources();
  } catch (failure) {
    throw new Error(errorMessage(failure, "Couldn't list your screens and windows."));
  }
  const { sources, audio } = (raw ?? {}) as { sources?: unknown; audio?: unknown };
  const list = Array.isArray(sources) ? sources : [];
  return {
    audio: audio === true,
    sources: list
      .filter((item) => typeof item?.id === "string" && (item.kind === "screen" || item.kind === "window"))
      .map((item) => ({
        id: item.id,
        kind: item.kind,
        name: typeof item.name === "string" && item.name ? item.name : item.kind === "screen" ? "Screen" : "Window",
        detail: typeof item.detail === "string" ? item.detail : "",
        thumbnail: thumbnailBytes(item.thumbnail),
      })),
  };
}

/** How long the frame socket has to open before starting counts as failed. */
const OPEN_TIMEOUT_MS = 5000;
/** The rate the share's sound is sent at. */
const AUDIO_RATE = 48_000;

/** What a capture tells its share when it changes by itself. */
export interface CaptureEvents {
  /** The capture stopped (the window closed, or the socket dropped), with why. Told once. */
  ended(reason: string): void;
  /** The sound stopped while the picture goes on. */
  soundLost(): void;
}

const ended = () => new Error("The screen share has ended.");

/**
 * One native capture and the tracks it feeds. `start` again switches the
 * source while the tracks stay the same, so the share carries on as it is
 * published.
 */
export class NativeCapture {
  readonly video: MediaStreamTrack;
  private readonly writer: WritableStreamDefaultWriter<VideoFrame>;
  private readonly capture: CaptureBackend;
  private socket?: WebSocket;
  /** The socket of the capture a switch replaces, while the switch runs. */
  private replaced?: WebSocket;
  /** The running capture's, for stopping it and no other. */
  private url = "";
  private context?: AudioContext;
  private node?: AudioWorkletNode;
  private sound?: MediaStreamTrack;
  private done = false;
  /** The last frame's time, in µs: one clock, always rising, for the whole share. */
  private stamp = 0;

  constructor(private readonly events: CaptureEvents) {
    const capture = backend();
    const Generator = generatorClass();
    if (!capture || !Generator) throw new Error("Screen capture isn't available here.");
    this.capture = capture;
    const generator = new Generator({ kind: "video" });
    // Text and edges stay sharp rather than motion smooth, as with the system picker.
    generator.contentHint = "detail";
    this.video = generator;
    this.writer = generator.writable.getWriter();
  }

  /** The share's sound, while it is sent. */
  get audio(): MediaStreamTrack | null {
    return this.sound ?? null;
  }

  /** Captures `options.source`, or switches to it. Rejects with a reason to show. */
  async start(options: CaptureStart): Promise<void> {
    if (this.done) throw ended();
    if (options.audio) await this.openSound();
    if (this.done) throw ended();
    // The native side stops the capture a switch replaces before it answers,
    // so that socket closes first: expected, not the share ending.
    const old = this.socket;
    this.socket = undefined;
    this.replaced = old;
    let started: Started;
    try {
      started = await this.capture.start(options);
    } catch (failure) {
      this.replaced = undefined;
      // A switch that failed leaves the running capture as it was, unless it ended meanwhile.
      if (old && !this.done) {
        if (old.readyState === WebSocket.OPEN) this.socket = old;
        else this.finish("The screen share stopped.");
      }
      throw new Error(errorMessage(failure, "Couldn't start sharing that."));
    }
    this.replaced = undefined;
    old?.close();
    if (this.done) {
      // Stopped while starting: the capture that just started goes too.
      void this.capture.stop(started.url).catch(() => undefined);
      throw ended();
    }
    this.url = started.url;
    try {
      await this.connect(started.url);
    } catch (failure) {
      // Nothing streams any more: the capture is over.
      await this.stop();
      throw failure;
    }
    if (this.done) throw ended();
    // The system refused the sound: the picture goes on without it.
    if (!started.audio) this.dropSound();
  }

  /** False once the capture has stopped, by `stop` or by itself. */
  get running(): boolean {
    return !this.done;
  }

  /** Stops sending the system's sound, after a switch without it. */
  dropSound(): void {
    this.sound?.stop();
    this.sound = undefined;
    this.node?.disconnect();
    this.node = undefined;
    void this.context?.close().catch(() => undefined);
    this.context = undefined;
  }

  /** Ends the capture and its tracks. Nothing is told. */
  async stop(): Promise<void> {
    if (this.done) return;
    this.close();
    if (this.url) await this.capture.stop(this.url).catch(() => undefined);
  }

  private close(): void {
    this.done = true;
    for (const socket of [this.socket, this.replaced]) socket?.close();
    this.socket = this.replaced = undefined;
    void this.writer.close().catch(() => undefined);
    this.video.stop();
    this.dropSound();
  }

  /** Capture stopped by itself: everything is let go, and the share told. */
  private finish(reason: string): void {
    if (this.done) return;
    this.close();
    if (this.url) void this.capture.stop(this.url).catch(() => undefined);
    this.events.ended(reason || "The screen share stopped.");
  }

  private connect(url: string): Promise<void> {
    const socket = this.capture.socket?.(url) ?? new WebSocket(url);
    socket.binaryType = "arraybuffer";
    this.socket = socket;
    return new Promise((resolve, reject) => {
      let open = false;
      const timer = setTimeout(() => socket.close(), OPEN_TIMEOUT_MS);
      socket.onopen = () => {
        open = true;
        clearTimeout(timer);
        resolve();
      };
      socket.onmessage = (event: MessageEvent) => {
        if (socket === this.socket && event.data instanceof ArrayBuffer) this.receive(parseCaptureMessage(event.data));
      };
      socket.onclose = () => {
        clearTimeout(timer);
        if (!open) {
          if (socket === this.socket) this.socket = undefined;
          reject(new Error("Couldn't reach the screen capture."));
        } else if (socket === this.socket) {
          this.finish("The screen share stopped.");
        }
      };
    });
  }

  private receive(message: CaptureMessage | null): void {
    if (!message || this.done) return;
    if (message.type === "ended") this.finish(message.reason);
    else if (message.type === "video") this.frame(message);
    else if (message.type === "soundEnded") {
      if (!this.sound) return;
      this.dropSound();
      this.events.soundLost();
    } else if (this.node && this.context) {
      const planes = planarAt(message.samples, message.channels, message.sampleRate, this.context.sampleRate);
      this.node.port.postMessage(planes, planes.map((plane) => plane.buffer));
    }
  }

  private frame({ width, height, data }: Extract<CaptureMessage, { type: "video" }>): void {
    // The encoder is behind: this frame is dropped rather than queued, so the share stays live.
    if (this.writer.desiredSize !== null && this.writer.desiredSize <= 0) return;
    this.stamp = Math.max(Math.round(performance.now() * 1000), this.stamp + 1);
    let frame: VideoFrame;
    try {
      frame = new VideoFrame(data, { format: "I420", codedWidth: width, codedHeight: height, timestamp: this.stamp });
    } catch {
      return;
    }
    void this.writer.write(frame).catch(() => undefined).finally(() => frame.close());
  }
  private async openSound(): Promise<void> {
    if (this.sound) return;
    const context = new AudioContext({ latencyHint: "interactive", sampleRate: AUDIO_RATE });
    try {
      await context.audioWorklet.addModule(workletUrl);
      const node = new AudioWorkletNode(context, "invid-share-audio", { numberOfInputs: 0, outputChannelCount: [2] });
      const destination = context.createMediaStreamDestination();
      node.connect(destination);
      await context.resume().catch(() => undefined);
      this.context = context;
      this.node = node;
      this.sound = destination.stream.getAudioTracks()[0];
    } catch {
      // The picture is shared without the sound rather than not at all.
      void context.close().catch(() => undefined);
    }
  }
}
