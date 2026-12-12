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
  /**
   * The server's id when it was first connected to. A voice pass is made out
   * to this id, so a server that later claims another id (perhaps one it
   * wants to impersonate) is refused.
   */
  serverId?: string;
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

// Voice settings: devices, how the microphone opens, sounds and hotkeys.

/** How the microphone decides to transmit. */
export type TransmitMode = "voice" | "ptt" | "continuous";

/** A key combination bound to an action (services/voice/hotkeys.ts). */
export interface Hotkey {
  action: string;
  /** Modifiers then a key code, as in "Control+Shift+KeyM"; empty until set. */
  keys: string;
}

export interface VoicePrefs {
  inputId: string;
  outputId: string;
  noiseSuppression: boolean;
  echoCancellation: boolean;
  autoGainControl: boolean;
  transmit: TransmitMode;
  /** Voice activation opens the microphone above this level, in dBFS. */
  sensitivity: number;
  /** How long the microphone stays open after the push-to-talk key is let go. */
  pttReleaseMs: number;
  /** Everything heard from the channel, 0 to 1. */
  outputVolume: number;
  /** A built-in sound pack's id ("off" for no sounds), or "custom:<id>" for an imported one. */
  soundPack: string;
  soundVolume: number;
  /** Sound events switched off. */
  soundsOff: string[];
  hotkeys: Hotkey[];
  /** Whether hotkeys work while another app has the focus. */
  globalHotkeys: boolean;
  /** People this person has turned down or up, 0 to 2. */
  userVolume: Record<string, number>;
  /** People this person does not want to hear. */
  mutedUsers: number[];
  /** Whether mute and deafen are kept for the next connection, as TeamSpeak does. */
  rememberMute: boolean;
  muted: boolean;
  deafened: boolean;
  /** Minutes without input before going away; 0 never. */
  autoAwayMinutes: number;
  /** Mute and deafen while away, and undo it on return. */
  awayMutes: boolean;
  awayMessage: string;
  /** Whether the server log panel is open beside the chat. */
  showLog: boolean;
  /** Kinds of server log entry hidden by its filters. */
  logHidden: string[];
  /** The server log's feed is muted: nothing new is added and nothing is counted. */
  logMuted: boolean;
}

const PREFS_KEY = "invid.voice.prefs";
export const DEFAULT_VOICE_PREFS: VoicePrefs = {
  inputId: "",
  outputId: "",
  noiseSuppression: true,
  echoCancellation: true,
  autoGainControl: true,
  transmit: "voice",
  sensitivity: -45,
  pttReleaseMs: 200,
  outputVolume: 1,
  soundPack: "tones",
  soundVolume: 0.6,
  soundsOff: [],
  hotkeys: [],
  globalHotkeys: true,
  userVolume: {},
  mutedUsers: [],
  rememberMute: true,
  muted: false,
  deafened: false,
  autoAwayMinutes: 10,
  awayMutes: false,
  awayMessage: "",
  showLog: false,
  logHidden: [],
  logMuted: false,
};

export function loadVoicePrefs(): VoicePrefs {
  try {
    const stored = JSON.parse(localStorage.getItem(PREFS_KEY) || "{}") as Partial<VoicePrefs> & { soundsEnabled?: boolean };
    // A short-lived switch for sounds is now the "No sounds" pack.
    const { soundsEnabled, ...rest } = stored;
    const prefs = { ...DEFAULT_VOICE_PREFS, ...rest };
    if (soundsEnabled === false) prefs.soundPack = "off";
    if (!Array.isArray(prefs.hotkeys)) prefs.hotkeys = [];
    if (!Array.isArray(prefs.soundsOff)) prefs.soundsOff = [];
    if (!Array.isArray(prefs.mutedUsers)) prefs.mutedUsers = [];
    if (!prefs.userVolume || typeof prefs.userVolume !== "object") prefs.userVolume = {};
    return prefs;
  } catch {
    return DEFAULT_VOICE_PREFS;
  }
}

const prefsListeners = new Set<(prefs: VoicePrefs) => void>();

/** Called with the new settings whenever they are saved. */
export function onVoicePrefs(listener: (prefs: VoicePrefs) => void): () => void {
  prefsListeners.add(listener);
  return () => void prefsListeners.delete(listener);
}

export function saveVoicePrefs(prefs: VoicePrefs): void {
  localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
  for (const listener of prefsListeners) listener(prefs);
}
