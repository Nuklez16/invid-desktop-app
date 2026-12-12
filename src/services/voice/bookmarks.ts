// Voice servers the person has connected to, kept in local storage like the
// other preferences (src/app/prefs.ts). A server password is never saved.

import { DEFAULT_PORT } from "./types";

export interface Bookmark {
  host: string;
  port: number;
  /** The server's name when it was last connected to. */
  name: string;
  /**
   * The certificate fingerprint the person accepted, for a server with a
   * self-signed certificate. Absent when a public authority vouches for it.
   */
  pin?: string;
}

const KEY = "invid.voice.servers";
const MAX = 20;

export const addressOf = ({ host, port }: { host: string; port: number }) => {
  const shown = host.includes(":") ? `[${host}]` : host;
  return port === DEFAULT_PORT ? shown : `${shown}:${port}`;
};

const same = (a: { host: string; port: number }, b: { host: string; port: number }) =>
  a.host.toLowerCase() === b.host.toLowerCase() && a.port === b.port;

/** Reads `host`, `host:port` or `[ipv6]:port`. Null when it is not an address. */
export function parseAddress(text: string): { host: string; port: number } | null {
  const value = text.trim().replace(/^[a-z]+:\/\//i, "").replace(/\/.*$/, "");
  const match = /^\[([0-9a-f:]+)\](?::(\d{1,5}))?$/i.exec(value) ?? /^([a-z0-9.-]+)(?::(\d{1,5}))?$/i.exec(value);
  if (!match) return null;
  const port = match[2] ? Number(match[2]) : DEFAULT_PORT;
  if (port < 1 || port > 65535 || match[1].length > 253) return null;
  return { host: match[1], port };
}

export function loadBookmarks(): Bookmark[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(KEY) || "[]");
    if (!Array.isArray(stored)) return [];
    return stored.filter((item): item is Bookmark => typeof item?.host === "string" && Number.isInteger(item?.port));
  } catch {
    return [];
  }
}

export const findBookmark = (address: { host: string; port: number }) =>
  loadBookmarks().find((bookmark) => same(bookmark, address));

/** Saves a server, most recent first. */
export function saveBookmark(bookmark: Bookmark): void {
  const rest = loadBookmarks().filter((item) => !same(item, bookmark));
  localStorage.setItem(KEY, JSON.stringify([bookmark, ...rest].slice(0, MAX)));
}

export function removeBookmark(bookmark: { host: string; port: number }): void {
  localStorage.setItem(KEY, JSON.stringify(loadBookmarks().filter((item) => !same(item, bookmark))));
}

// Microphone and speaker choices.
export interface VoicePrefs {
  inputId: string;
  outputId: string;
  noiseSuppression: boolean;
  echoCancellation: boolean;
}

const PREFS_KEY = "invid.voice.prefs";
const defaults: VoicePrefs = { inputId: "", outputId: "", noiseSuppression: true, echoCancellation: true };

export function loadVoicePrefs(): VoicePrefs {
  try {
    return { ...defaults, ...JSON.parse(localStorage.getItem(PREFS_KEY) || "{}") };
  } catch {
    return defaults;
  }
}

export function saveVoicePrefs(prefs: VoicePrefs): void {
  localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
}
