import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { disable as disableAutostart, enable as enableAutostart, isEnabled as isAutostart } from "@tauri-apps/plugin-autostart";
import { SITE } from "../services/api/client";

/** Opens a page of the site in the user's browser. `path` is root-relative. */
export function openSite(path: string): void {
  if (!path.startsWith("/") || path.startsWith("//")) return;
  if (isTauri()) void invoke("open_site", { path }).catch(() => undefined);
  else window.open(`${SITE}${path}`, "_blank", "noopener");
}

/**
 * Opens a web link (http or https, already checked with `safeUrl` from
 * services/voice/links.ts) in the user's browser. The desktop app checks it
 * again before handing it to the system.
 */
export function openExternal(url: string): void {
  if (isTauri()) void invoke("open_external", { url }).catch(() => undefined);
  else window.open(url, "_blank", "noopener,noreferrer");
}

/**
 * Fetches a picture linked from a channel's description (already checked with
 * `safeUrl`). The app's CSP allows no web images, so the desktop app fetches
 * it, refusing local addresses and anything but PNG, JPEG, GIF and WebP, and
 * the page shows the result from a `blob:` URL. Rejects when it can't be had.
 * Outside the desktop app (the browser preview) it resolves to null, and the
 * caller loads the address itself.
 */
export async function loadImage(url: string): Promise<Blob | null> {
  if (!isTauri()) return null;
  const picture = await invoke<{ type: string; data: string }>("load_image", { url });
  const binary = atob(picture.data);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index);
  return new Blob([bytes], { type: picture.type });
}

/** A notification link from the server: root-relative, or absolute on the site. */
export function sitePath(link: string | null | undefined): string | null {
  if (!link) return null;
  try {
    const url = new URL(link, SITE);
    return url.origin === SITE ? `${url.pathname}${url.search}${url.hash}` : null;
  } catch {
    return null;
  }
}

export const profilePath = (id: number) => `/profile/id/${id}`;

/** Brings the window forward, out of the tray or from minimised, with the focus. */
export function showWindow(): void {
  if (isTauri()) void invoke("show_window").catch(() => undefined);
}

export type TrayVoice = "off" | "silent" | "speaking" | "muted" | "deafened";

// Keep transitions in order even when a previous native update is pending.
let pending = Promise.resolve();
function updateTray(command: string, args: Record<string, unknown>): void {
  if (isTauri()) pending = pending.then(() => invoke<void>(command, args)).catch(() => undefined);
}

export function setVoiceActivity(voice: TrayVoice): void {
  updateTray("set_voice_activity", { voice });
}

/** Sets the unread dot on the tray icon and the count on the taskbar button. */
export function setUnreadBadge(count: number): void {
  updateTray("set_unread", { count });
}

/** Whether the app opens, in the tray, when the user signs in to the computer. */
export const openAtSignIn = {
  available: isTauri(),
  get: () => isAutostart(),
  set: (on: boolean) => (on ? enableAutostart() : disableAutostart()),
};

/** Closing the window only hides it to the tray; Quit exits the app. */
export const canQuit = isTauri();

/** Asks to quit. The app goes offline first, then exits (see onQuitRequested). */
export function requestQuit(): void {
  void invoke("request_quit").catch(() => undefined);
}

/** Exits now. */
export function quitApp(): void {
  void invoke("quit_app").catch(() => undefined);
}

/**
 * Runs `handler` when Quit is picked, here or in the tray menu. The handler
 * ends by calling quitApp; the app exits on its own if it takes too long.
 */
export function onQuitRequested(handler: () => void): () => void {
  if (!isTauri()) return () => undefined;
  const off = listen("quit-requested", handler);
  return () => void off.then((unlisten) => unlisten(), () => undefined);
}

/**
 * Saves bytes into the Downloads folder under `name` (or "name (2)" beside a
 * file already there) and resolves to where they went. Null outside the app,
 * where the browser's own download is used instead.
 */
export async function saveDownload(name: string, bytes: Uint8Array<ArrayBuffer>): Promise<string | null> {
  if (!isTauri()) return null;
  const header = btoa(String.fromCharCode(...new TextEncoder().encode(name)));
  return invoke<string>("save_download", bytes, { headers: { "x-name": header } });
}

/** Opens the file manager at a file saveDownload put in Downloads. */
export function showDownload(path: string): Promise<void> {
  return invoke<void>("show_download", { path });
}
