// Voice servers the person has connected to, kept in local storage like the
// other preferences (src/app/prefs.ts). A server password is never saved.
// Voice settings are in prefs.ts.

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
  /**
   * The server's id when it was first connected to. A voice pass is made out
   * to this id, so a server that later claims another id (perhaps one it
   * wants to impersonate) is refused.
   */
  serverId?: string;
  /** Connect to this server when the app opens. At most one saved server has it. */
  startup?: true;
}

const legacy = "invid.voice.servers";
let KEY = legacy;
let account = 0;

/**
 * Saved servers are kept per account from here on. The first account to sign
 * in on this computer takes the list saved before that; nothing is uploaded
 * by this (see bookmarkSync).
 */
export function bookmarkAccount(id: number): void {
  account = id;
  KEY = `${legacy}.${id}`;
  const old = localStorage.getItem(legacy);
  if (old && !localStorage.getItem(KEY)) {
    localStorage.setItem(KEY, old);
    localStorage.removeItem(legacy);
  }
}

/** Replaces the list with a synced one, unless another account has signed in since. */
export function replaceBookmarks(id: number, items: Bookmark[]): void {
  if (id !== account) return;
  localStorage.setItem(KEY, JSON.stringify(items.slice(0, MAX)));
  window.dispatchEvent(new Event("invid-bookmarks"));
}

const syncKey = () => `invid.voice.sync.${account}`;

/**
 * Whether this account's saved servers (name and address only) are synced
 * with Invid.au: the person's choice, or null before they have been asked.
 */
export function bookmarkSync(): boolean | null {
  const choice = localStorage.getItem(syncKey());
  return choice === null ? null : choice === "on";
}

export function setBookmarkSync(on: boolean): void {
  localStorage.setItem(syncKey(), on ? "on" : "off");
  window.dispatchEvent(new Event("invid-bookmark-sync"));
}
const MAX = 20;

export const addressOf = ({ host, port }: { host: string; port: number }) => {
  const shown = host.includes(":") ? `[${host}]` : host;
  return port === DEFAULT_PORT ? shown : `${shown}:${port}`;
};

/** Whether two addresses are the same server: host names compare without case. */
export const sameAddress = (a: { host: string; port: number }, b: { host: string; port: number }) =>
  a.host.toLowerCase() === b.host.toLowerCase() && a.port === b.port;
const same = sameAddress;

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

/** Saves a server, most recent first, its host name in lower case. */
export function saveBookmark(bookmark: Bookmark): void {
  bookmark = { ...bookmark, host: bookmark.host.toLowerCase() };
  const rest = loadBookmarks().filter((item) => !same(item, bookmark));
  localStorage.setItem(KEY, JSON.stringify([bookmark, ...rest].slice(0, MAX)));
}

/** Makes `server` the one connected to on startup (on: true), or no server (on: false). */
export function setStartupServer(server: { host: string; port: number }, on: boolean): void {
  const updated = loadBookmarks().map(({ startup: _, ...bookmark }) => (on && same(bookmark, server) ? { ...bookmark, startup: true as const } : bookmark));
  localStorage.setItem(KEY, JSON.stringify(updated));
}

export function removeBookmark(bookmark: { host: string; port: number }): void {
  localStorage.setItem(KEY, JSON.stringify(loadBookmarks().filter((item) => !same(item, bookmark))));
  // A removal reaches the account's other devices at once when sync is on.
  window.dispatchEvent(new Event("invid-bookmark-sync"));
}

// Voice settings used to live here; screens still import them from this file.
export * from "./prefs";
