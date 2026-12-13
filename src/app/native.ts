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

/** Sets the unread dot on the tray icon and the count on the taskbar button. */
export function setUnreadBadge(count: number): void {
  if (isTauri()) void invoke("set_unread", { count }).catch(() => undefined);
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
