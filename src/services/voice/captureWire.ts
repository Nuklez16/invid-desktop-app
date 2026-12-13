// What screen sharing sends and how: the choices offered, the bitrate each is
// encoded at, and the messages the native capture streams to the page over
// its loopback socket (src-tauri). Plain code, so it is tested on its own.

/** The resolutions offered, by height; the width is 16:9 of it. */
export const SHARE_HEIGHTS = [720, 1080] as const;
export const SHARE_FRAME_RATES = [15, 30, 60] as const;

export type ShareHeight = (typeof SHARE_HEIGHTS)[number];
export type ShareFrameRate = (typeof SHARE_FRAME_RATES)[number];

/** How a screen is shared, as picked in the screen share popover. */
export interface ShareSettings {
  height: ShareHeight;
  fps: ShareFrameRate;
  audio: boolean;
}

export const DEFAULT_SHARE_SETTINGS: ShareSettings = { height: 1080, fps: 30, audio: true };

/** The largest frame for a resolution: the share is scaled to fit inside it. */
export const shareBox = (height: ShareHeight) => ({ width: Math.round((height * 16) / 9), height });

/**
 * The most a share is encoded at, in bits a second. 1080p at 30 frames is
 * the 4 Mbps screen shares have always had; the rest scale from it.
 */
const BITRATES: Record<ShareHeight, Record<ShareFrameRate, number>> = {
  720: { 15: 1_500_000, 30: 2_500_000, 60: 3_500_000 },
  1080: { 15: 2_500_000, 30: 4_000_000, 60: 6_000_000 },
};

export const shareBitrate = (height: ShareHeight, fps: ShareFrameRate) => BITRATES[height][fps];

/** "1080p · 30 fps · audio on" */
export const shareSummary = (settings: ShareSettings) =>
  `${settings.height}p · ${settings.fps} fps · ${settings.audio ? "audio on" : "no audio"}`;

/**
 * One message from the capture socket. Frames carry no time: the page stamps
 * each as it arrives, so a share keeps one clock across source switches.
 */
export type CaptureMessage =
  /** An I420 frame: `data` is width × height luma, then the two quarter-size chroma planes. */
  | { type: "video"; width: number; height: number; data: Uint8Array }
  /** Interleaved PCM. */
  | { type: "audio"; sampleRate: number; channels: number; samples: Float32Array }
  /** The window closed or capture failed. */
  | { type: "ended"; reason: string }
  /** The sound stopped; the picture goes on. */
  | { type: "soundEnded" };

const VIDEO = 1;
const AUDIO = 2;
const ENDED = 3;
const SOUND_ENDED = 4;
const VIDEO_HEADER = 9;
const AUDIO_HEADER = 6;

/**
 * Reads a capture socket message: a type byte, then its header (little
 * endian) and body. Returns null for anything malformed or unknown, which is
 * skipped rather than ending the share.
 */
export function parseCaptureMessage(buffer: ArrayBuffer): CaptureMessage | null {
  if (buffer.byteLength < 1) return null;
  const view = new DataView(buffer);
  switch (view.getUint8(0)) {
    case VIDEO: {
      if (buffer.byteLength < VIDEO_HEADER) return null;
      const width = view.getUint32(1, true);
      const height = view.getUint32(5, true);
      // Chroma planes are half the size each way, rounded up.
      const size = width * height + 2 * Math.ceil(width / 2) * Math.ceil(height / 2);
      if (!width || !height || buffer.byteLength - VIDEO_HEADER < size) return null;
      return { type: "video", width, height, data: new Uint8Array(buffer, VIDEO_HEADER, size) };
    }
    case AUDIO: {
      if (buffer.byteLength < AUDIO_HEADER) return null;
      const sampleRate = view.getUint32(1, true);
      const channels = view.getUint8(5);
      const count = Math.floor((buffer.byteLength - AUDIO_HEADER) / 4);
      if (!sampleRate || !channels || count % channels !== 0) return null;
      // The body starts at an odd offset, so it is read out rather than viewed.
      const samples = new Float32Array(count);
      for (let index = 0; index < count; index++) samples[index] = view.getFloat32(AUDIO_HEADER + index * 4, true);
      return { type: "audio", sampleRate, channels, samples };
    }
    case ENDED:
      return { type: "ended", reason: new TextDecoder().decode(new Uint8Array(buffer, 1)).trim() };
    case SOUND_ENDED:
      return { type: "soundEnded" };
    default:
      return null;
  }
}

/**
 * Splits interleaved PCM into one array per channel, at `rate`. The sound of a
 * share is mixed by the system at its own rate, usually the same; when not,
 * it is resampled linearly, which is plenty for a stream's sound.
 */
export function planarAt(samples: Float32Array, channels: number, from: number, rate: number): Float32Array[] {
  const frames = samples.length / channels;
  const out = Math.round((frames * rate) / from);
  const planes: Float32Array[] = [];
  for (let channel = 0; channel < channels; channel++) {
    const plane = new Float32Array(out);
    for (let index = 0; index < out; index++) {
      const at = from === rate ? index : (index * from) / rate;
      const before = Math.min(frames - 1, Math.floor(at));
      const after = Math.min(frames - 1, before + 1);
      const weight = at - before;
      plane[index] = samples[before * channels + channel] * (1 - weight) + samples[after * channels + channel] * weight;
    }
    planes.push(plane);
  }
  return planes;
}

/** A thumbnail as the native side sends it, base64, as bytes. Null when missing or not base64. */
export function thumbnailBytes(value: unknown): Uint8Array | null {
  if (typeof value !== "string" || !value) return null;
  try {
    return Uint8Array.from(atob(value), (char) => char.charCodeAt(0));
  } catch {
    return null;
  }
}
