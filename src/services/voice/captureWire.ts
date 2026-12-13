// Native capture quality settings and thumbnails.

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

/** A thumbnail as the native side sends it, base64, as bytes. Null when missing or not base64. */
export function thumbnailBytes(value: unknown): Uint8Array | null {
  if (typeof value !== "string" || !value) return null;
  try {
    return Uint8Array.from(atob(value), (char) => char.charCodeAt(0));
  } catch {
    return null;
  }
}
