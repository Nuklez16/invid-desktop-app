// Voice settings: devices, how the microphone opens, sounds and hotkeys. Kept
// in local storage like the app's other preferences (src/app/prefs.ts).

import { DEFAULT_SHARE_SETTINGS, SHARE_FRAME_RATES, SHARE_HEIGHTS, type ShareFrameRate, type ShareHeight } from "./captureWire.ts";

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
  autoSensitivity: boolean;
  voiceReleaseMs: number;
  /** 2 from 0.6.3, when the default release went from 225 to 500 ms. */
  voiceReleaseVersion: number;
  /** How long the microphone stays open after the push-to-talk key is let go. */
  pttReleaseMs: number;
  /** Everything heard from the channel, 0 to 1. */
  outputVolume: number;
  /** A built-in sound pack's id ("off" for no sounds), or "custom:<id>" for an imported one. */
  soundPack: string;
  soundVolume: number;
  /** Sound events switched off. */
  soundsOff: string[];
  /** The voice mention sound (sounds.ts `playMentionSound`), apart from the pack's event switches. */
  mentionSound: boolean;
  /** Its own volume, 0 to 1. */
  mentionVolume: number;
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
  /** Whether the Members panel is open beside the chat. */
  showUsers: boolean;
  /** How the Members panel groups people. */
  membersGroup: "status" | "role";
  /** Developer statistics: the engine's timing figures, shown in Settings and added to Copy diagnostics. */
  developerStats: boolean;
  /** Kinds of server log entry hidden by its filters. */
  logHidden: string[];
  /** The server log's feed is muted: nothing new is added and nothing is counted. */
  logMuted: boolean;
  /** How the screen was last shared, offered again in the screen share popover. */
  shareHeight: ShareHeight;
  shareFps: ShareFrameRate;
  shareAudio: boolean;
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
  autoSensitivity: false,
  voiceReleaseMs: 500,
  voiceReleaseVersion: 2,
  pttReleaseMs: 200,
  outputVolume: 1,
  soundPack: "tones",
  soundVolume: 0.6,
  soundsOff: [],
  mentionSound: true,
  mentionVolume: 0.8,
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
  showUsers: false,
  membersGroup: "status",
  developerStats: false,
  logHidden: [],
  logMuted: false,
  shareHeight: DEFAULT_SHARE_SETTINGS.height,
  shareFps: DEFAULT_SHARE_SETTINGS.fps,
  shareAudio: DEFAULT_SHARE_SETTINGS.audio,
};

const finite = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);

/**
 * Settings as stored, each field checked for its type: anything missing or
 * not what it should be (an older version's, or edited by hand) is the
 * default instead, so nothing downstream gets a NaN volume or a null hotkey.
 */
export function cleanVoicePrefs(stored: unknown): VoicePrefs {
  const raw = (stored && typeof stored === "object" ? stored : {}) as Record<string, unknown>;
  const prefs: Record<string, unknown> = { ...DEFAULT_VOICE_PREFS };
  for (const [key, fallback] of Object.entries(DEFAULT_VOICE_PREFS)) {
    const value = raw[key];
    if (value === undefined) continue;
    if (typeof fallback === "boolean" || typeof fallback === "string") {
      if (typeof value === typeof fallback) prefs[key] = value;
    } else if (typeof fallback === "number") {
      if (finite(value)) prefs[key] = value;
    }
  }
  const strings = (value: unknown) => (Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : []);
  prefs.soundsOff = strings(raw.soundsOff);
  prefs.logHidden = strings(raw.logHidden);
  prefs.mutedUsers = Array.isArray(raw.mutedUsers) ? raw.mutedUsers.filter((id): id is number => Number.isSafeInteger(id)) : [];
  prefs.hotkeys = Array.isArray(raw.hotkeys)
    ? raw.hotkeys.filter((item): item is Hotkey => typeof item?.action === "string" && typeof item?.keys === "string").map(({ action, keys }) => ({ action, keys }))
    : [];
  const volumes: Record<string, number> = {};
  if (raw.userVolume && typeof raw.userVolume === "object" && !Array.isArray(raw.userVolume)) {
    for (const [id, volume] of Object.entries(raw.userVolume)) if (finite(volume)) volumes[id] = Math.min(2, Math.max(0, volume));
  }
  prefs.userVolume = volumes;
  if (!["voice", "ptt", "continuous"].includes(prefs.transmit as string)) prefs.transmit = DEFAULT_VOICE_PREFS.transmit;
  if (!["status", "role"].includes(prefs.membersGroup as string)) prefs.membersGroup = DEFAULT_VOICE_PREFS.membersGroup;
  prefs.outputVolume = Math.min(1, Math.max(0, prefs.outputVolume as number));
  prefs.soundVolume = Math.min(1, Math.max(0, prefs.soundVolume as number));
  prefs.mentionVolume = Math.min(1, Math.max(0, prefs.mentionVolume as number));
  // Before 0.6.3 the default was 225 ms, saved with everything else; move
  // those to the new default once. A value chosen since is kept.
  if (raw.voiceReleaseVersion === undefined && raw.voiceReleaseMs === 225) prefs.voiceReleaseMs = DEFAULT_VOICE_PREFS.voiceReleaseMs;
  prefs.voiceReleaseVersion = DEFAULT_VOICE_PREFS.voiceReleaseVersion;
  prefs.voiceReleaseMs = Math.round(Math.min(1500, Math.max(50, prefs.voiceReleaseMs as number)));
  prefs.sensitivity = Math.round(Math.min(0, Math.max(-70, prefs.sensitivity as number)));
  prefs.pttReleaseMs = Math.round(Math.min(1000, Math.max(0, prefs.pttReleaseMs as number)));
  prefs.autoAwayMinutes = Math.max(0, prefs.autoAwayMinutes as number);
  if (!(SHARE_HEIGHTS as readonly number[]).includes(prefs.shareHeight as number)) prefs.shareHeight = DEFAULT_VOICE_PREFS.shareHeight;
  if (!(SHARE_FRAME_RATES as readonly number[]).includes(prefs.shareFps as number)) prefs.shareFps = DEFAULT_VOICE_PREFS.shareFps;
  // A short-lived switch for sounds is now the "No sounds" pack.
  if (raw.soundsEnabled === false) prefs.soundPack = "off";
  return prefs as unknown as VoicePrefs;
}

export function loadVoicePrefs(): VoicePrefs {
  try {
    return cleanVoicePrefs(JSON.parse(localStorage.getItem(PREFS_KEY) || "{}"));
  } catch {
    return cleanVoicePrefs({});
  }
}

const prefsListeners = new Set<(prefs: VoicePrefs) => void>();

/** Called with the new settings whenever they are saved. Returns the unsubscribe. */
export function onVoicePrefs(listener: (prefs: VoicePrefs) => void): () => void {
  prefsListeners.add(listener);
  return () => void prefsListeners.delete(listener);
}

export function saveVoicePrefs(prefs: VoicePrefs): void {
  localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
  for (const listener of prefsListeners) listener(prefs);
}
