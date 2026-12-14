// The native picker supplies thumbnails and opaque source identifiers.
import { invoke, isTauri } from "@tauri-apps/api/core";
import { errorMessage } from "../../components/ui";
import { thumbnailBytes } from "./captureWire";
import { onLinux, onWindows } from "../../app/platform.ts";

export interface CaptureSource {
  id: string;
  kind: "screen" | "window";
  name: string;
  /** e.g. "2560 × 1440 · Main", or a window's app. */
  detail: string;
  /** JPEG bytes. */
  thumbnail: Uint8Array | null;
}

/** An app playing sound, whose sound can go with a share (Linux). */
export interface SoundApp {
  id: string;
  name: string;
}

export interface CaptureList {
  sources: CaptureSource[];
  /** Whether the system's sound can be shared. */
  audio: boolean;
  /**
   * Linux: the desktop asks what to share (no sources here), and the sound
   * comes from one of these apps.
   */
  portal: boolean;
  apps: SoundApp[];
}

export function canCaptureNatively(): boolean {
  return isTauri() && (onWindows || onLinux);
}

/** The screens and windows that can be shared. Rejects when capture is unavailable. */
export async function listCaptureSources(): Promise<CaptureList> {
  if (!canCaptureNatively()) throw new Error("Screen capture isn't available here.");
  let raw: unknown;
  try {
    raw = await invoke("capture_sources");
  } catch (failure) {
    throw new Error(errorMessage(failure, "Couldn't list your screens and windows."));
  }
  const { sources, audio, portal, apps } = (raw ?? {}) as { sources?: unknown; audio?: unknown; portal?: unknown; apps?: unknown };
  const list = Array.isArray(sources) ? sources : [];
  return {
    audio: audio === true,
    portal: portal === true,
    apps: (Array.isArray(apps) ? apps : [])
      .filter((app) => typeof app?.id === "string" && app.id && typeof app.name === "string")
      .map((app) => ({ id: app.id, name: app.name || app.id })),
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
