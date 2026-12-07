import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { disable as disableAutostart, enable as enableAutostart, isEnabled as isAutostart } from "@tauri-apps/plugin-autostart";
import { SITE } from "../services/api/client";

/** Opens a page of the site in the user's browser. `path` is root-relative. */
export function openSite(path: string): void {
  if (!path.startsWith("/") || path.startsWith("//")) return;
  if (isTauri()) void invoke("open_site", { path }).catch(() => undefined);
  else window.open(`${SITE}${path}`, "_blank", "noopener");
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

/** Closing the window only hides it to the tray; this exits the app. */
export const canQuit = isTauri();
export function quitApp(): void {
  void invoke("quit_app").catch(() => undefined);
}

export function windowAction(action: "minimize" | "toggleMaximize" | "close"): void {
  if (isTauri()) void getCurrentWindow()[action]().catch(() => undefined);
}
