// Voice-server notifications (community.md section 5 of invid-voice-server).
//
// These are separate from Invid.au's: they never call an Invid.au endpoint
// and never touch the Invid.au unread summary, the bell, DM counts or the
// tray/taskbar badge (native `set_unread`). Invid.au's own notification
// settings do not change them, with one exception: the app-wide "Mute
// notifications" switch (tray menu and Settings → Messages) is the app's Do Not
// Disturb, and silences these too (`appDoNotDisturb`).
//
// Settings are kept per server in local storage under `invid.voice.notify.<serverId>`,
// apart from every Invid.au key (`invid.prefs`, `invid.session`, ...).

import { invoke, isTauri } from "@tauri-apps/api/core";
import { isPermissionGranted, onAction, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
import { mentionReasons, mentionsEqual, type MentionReason, type Mentions, type MentionSelf } from "./mentions.ts";
import { playMentionSound } from "./sounds.ts";

// Settings

/** What a server notifies about: every message, only mentions of you (the default), or nothing. */
export type ServerNotifyLevel = "all" | "mentions" | "nothing";
/** A channel follows the server ("default") or sets its own level. */
export type ChannelNotifyLevel = "default" | ServerNotifyLevel;

export interface ChannelNotifyPrefs {
  level: ChannelNotifyLevel;
  /** No notifications and no unread highlight for the channel. */
  muted: boolean;
}

export interface ServerNotifyPrefs {
  level: ServerNotifyLevel;
  /** @everyone and @here do not count as mentioning you. */
  suppressEveryone: boolean;
  /** Mentions of your roles do not count as mentioning you. */
  suppressRoles: boolean;
  /** No notifications and no unread highlights anywhere on the server. */
  muted: boolean;
  /** Channels set apart from the server, by channel id. Channels at the default are left out. */
  channels: Record<string, ChannelNotifyPrefs>;
}

export const SERVER_NOTIFY_LEVELS: { id: ServerNotifyLevel; label: string }[] = [
  { id: "all", label: "All messages" },
  { id: "mentions", label: "Only @mentions" },
  { id: "nothing", label: "Nothing" },
];

export const CHANNEL_NOTIFY_LEVELS: { id: ChannelNotifyLevel; label: string }[] = [
  { id: "default", label: "Default (follow the server)" },
  ...SERVER_NOTIFY_LEVELS,
];

export const DEFAULT_CHANNEL_NOTIFY_PREFS: ChannelNotifyPrefs = { level: "default", muted: false };
export const DEFAULT_SERVER_NOTIFY_PREFS: ServerNotifyPrefs = {
  level: "mentions",
  suppressEveryone: false,
  suppressRoles: false,
  muted: false,
  channels: {},
};

/** The local storage key prefix; the server id follows. */
export const NOTIFY_PREFS_KEY_PREFIX = "invid.voice.notify.";
export const notifyPrefsKey = (serverId: string) => `${NOTIFY_PREFS_KEY_PREFIX}${serverId}`;

const SERVER_LEVEL_IDS = SERVER_NOTIFY_LEVELS.map((item) => item.id);
const CHANNEL_LEVEL_IDS = CHANNEL_NOTIFY_LEVELS.map((item) => item.id);

/** Settings as stored, each field checked: anything missing or of the wrong type is the default. */
export function cleanServerNotifyPrefs(stored: unknown): ServerNotifyPrefs {
  const raw = (stored && typeof stored === "object" && !Array.isArray(stored) ? stored : {}) as Record<string, unknown>;
  const bool = (value: unknown, fallback: boolean) => (typeof value === "boolean" ? value : fallback);
  const channels: Record<string, ChannelNotifyPrefs> = {};
  if (raw.channels && typeof raw.channels === "object" && !Array.isArray(raw.channels)) {
    for (const [id, value] of Object.entries(raw.channels as Record<string, unknown>)) {
      const item = (value && typeof value === "object" ? value : {}) as Record<string, unknown>;
      const channel: ChannelNotifyPrefs = {
        level: CHANNEL_LEVEL_IDS.includes(item.level as ChannelNotifyLevel) ? (item.level as ChannelNotifyLevel) : "default",
        muted: bool(item.muted, false),
      };
      if (channel.level !== "default" || channel.muted) channels[id] = channel;
    }
  }
  return {
    level: SERVER_LEVEL_IDS.includes(raw.level as ServerNotifyLevel) ? (raw.level as ServerNotifyLevel) : DEFAULT_SERVER_NOTIFY_PREFS.level,
    suppressEveryone: bool(raw.suppressEveryone, DEFAULT_SERVER_NOTIFY_PREFS.suppressEveryone),
    suppressRoles: bool(raw.suppressRoles, DEFAULT_SERVER_NOTIFY_PREFS.suppressRoles),
    muted: bool(raw.muted, DEFAULT_SERVER_NOTIFY_PREFS.muted),
    channels,
  };
}

export function loadServerNotifyPrefs(serverId: string): ServerNotifyPrefs {
  try {
    return cleanServerNotifyPrefs(JSON.parse(localStorage.getItem(notifyPrefsKey(serverId)) || "{}"));
  } catch {
    return cleanServerNotifyPrefs({});
  }
}

const listeners = new Set<(serverId: string, prefs: ServerNotifyPrefs) => void>();

/**
 * Called whenever a server's notification settings change, here or in
 * another window of the app. Returns the unsubscribe.
 */
export function onServerNotifyPrefs(listener: (serverId: string, prefs: ServerNotifyPrefs) => void): () => void {
  listeners.add(listener);
  const storage = (event: StorageEvent) => {
    if (event.key?.startsWith(NOTIFY_PREFS_KEY_PREFIX)) {
      const serverId = event.key.slice(NOTIFY_PREFS_KEY_PREFIX.length);
      listener(serverId, loadServerNotifyPrefs(serverId));
    }
  };
  if (typeof window !== "undefined") window.addEventListener("storage", storage);
  return () => {
    listeners.delete(listener);
    if (typeof window !== "undefined") window.removeEventListener("storage", storage);
  };
}

export function saveServerNotifyPrefs(serverId: string, prefs: ServerNotifyPrefs): ServerNotifyPrefs {
  const clean = cleanServerNotifyPrefs(prefs);
  localStorage.setItem(notifyPrefsKey(serverId), JSON.stringify(clean));
  for (const listener of listeners) listener(serverId, clean);
  return clean;
}

/** Changes server-level settings, reading the stored ones first. Returns the saved settings. */
export function updateServerNotifyPrefs(serverId: string, patch: Partial<Omit<ServerNotifyPrefs, "channels">>): ServerNotifyPrefs {
  return saveServerNotifyPrefs(serverId, { ...loadServerNotifyPrefs(serverId), ...patch });
}

/** A channel's own settings (the default when it has none). */
export function channelNotifyPrefs(prefs: ServerNotifyPrefs, channelId: string): ChannelNotifyPrefs {
  return prefs.channels[channelId] ?? DEFAULT_CHANNEL_NOTIFY_PREFS;
}

/** Changes a channel's settings, for the channel context menu. Returns the saved server settings. */
export function updateChannelNotifyPrefs(serverId: string, channelId: string, patch: Partial<ChannelNotifyPrefs>): ServerNotifyPrefs {
  const prefs = loadServerNotifyPrefs(serverId);
  const channel = { ...channelNotifyPrefs(prefs, channelId), ...patch };
  const channels = { ...prefs.channels };
  if (channel.level === "default" && !channel.muted) delete channels[channelId];
  else channels[channelId] = channel;
  return saveServerNotifyPrefs(serverId, { ...prefs, channels });
}

/** The level that applies in a channel: its own, or the server's. */
export function effectiveNotifyLevel(prefs: ServerNotifyPrefs, channelId: string): ServerNotifyLevel {
  const own = channelNotifyPrefs(prefs, channelId).level;
  return own === "default" ? prefs.level : own;
}

/** Whether a channel is muted, itself or through its server: no notifications and no unread highlight. */
export function isChannelMuted(prefs: ServerNotifyPrefs, channelId: string): boolean {
  return prefs.muted || channelNotifyPrefs(prefs, channelId).muted;
}

/**
 * The app's own Do Not Disturb: the "Mute notifications" switch in the tray
 * menu and Settings → Messages (`muted` in src/app/prefs.ts, key `invid.prefs`).
 * Only read here, never written. Read from storage directly so this module
 * does not load the Invid.au message sound.
 */
export function appDoNotDisturb(): boolean {
  try {
    const stored = JSON.parse(localStorage.getItem("invid.prefs") || "{}") as { muted?: unknown };
    return stored.muted === true;
  } catch {
    return false;
  }
}

// Deciding

/** A voice-server message as far as notifying goes. */
export interface NotifyMessage {
  channelId: string;
  authorId: number;
  /** The mention metadata the server sent beside the message. */
  mentions?: Mentions | null;
  /** The mentions sealed in the message (OpenedMessage.mentions); undefined for a v1 or unopened message. */
  sealedMentions?: Mentions;
  /**
   * Set for an edit, with the mentions the message had before: an edit never
   * notifies again someone it already mentioned, and never notifies at "All
   * messages" unless it newly mentions you.
   */
  edit?: { previousMentions?: Mentions | null };
}

export interface NotifyContext {
  /** Who is reading: their id and the roles they hold on this server. */
  me: MentionSelf;
  /** Whether they are connected to the server, for @here. */
  connected: boolean;
  /** This server's settings (loadServerNotifyPrefs). */
  prefs: ServerNotifyPrefs;
  /** The voice-server channel on screen, or null when Voice mode is not showing one. */
  visibleChannelId: string | null;
  /** Whether the app's window has the focus. */
  focused: boolean;
  /** The app's Do Not Disturb (appDoNotDisturb). */
  dnd: boolean;
}

export type NotifySkip = "own" | "muted" | "dnd" | "level" | "suppressed" | "edit" | "on-screen";

export type NotifyDecision =
  | {
    notify: true;
    /** Whether it mentions you, after suppression: play the mention sound and count it. */
    mentioned: boolean;
    /** How it mentions you, after suppression. */
    reasons: MentionReason[];
  }
  | { notify: false; reason: NotifySkip };

/**
 * The mentions of you that can be believed: the sealed plaintext's must
 * match the server's metadata (section 4), so neither the server nor a
 * sender can make one notify alone.
 */
export function trustedMentionReasons(message: Pick<NotifyMessage, "mentions" | "sealedMentions">, me: MentionSelf, connected: boolean): MentionReason[] {
  if (!message.sealedMentions || !mentionsEqual(message.mentions, message.sealedMentions)) return [];
  return mentionReasons(message.sealedMentions, me, connected);
}

/** Whether to show a desktop notification for a message, and whether it is a mention. */
export function shouldNotify(message: NotifyMessage, context: NotifyContext): NotifyDecision {
  const { prefs, me } = context;
  if (message.authorId === me.id) return { notify: false, reason: "own" };
  if (isChannelMuted(prefs, message.channelId)) return { notify: false, reason: "muted" };
  if (context.dnd) return { notify: false, reason: "dnd" };

  const all = trustedMentionReasons(message, me, context.connected);
  let reasons = all.filter((reason) => {
    if (reason === "role") return !prefs.suppressRoles;
    if (reason === "everyone" || reason === "here") return !prefs.suppressEveryone;
    return true;
  });
  if (message.edit) {
    const before = message.edit.previousMentions
      ? mentionReasons(message.edit.previousMentions, me, context.connected)
      : [];
    if (before.length) reasons = [];
  }
  const mentioned = reasons.length > 0;

  const level = effectiveNotifyLevel(prefs, message.channelId);
  if (level === "nothing") return { notify: false, reason: "level" };
  if (!mentioned) {
    if (message.edit) return { notify: false, reason: "edit" };
    if (level === "mentions") return { notify: false, reason: all.length ? "suppressed" : "level" };
  }
  if (context.focused && context.visibleChannelId === message.channelId) return { notify: false, reason: "on-screen" };
  return { notify: true, mentioned, reasons };
}

// Showing

/** The longest notification body, in characters. */
export const NOTIFY_BODY_MAX = 140;

/** "Server · #channel". */
export const voiceNotificationTitle = (serverName: string, channelName: string) => `${serverName} · #${channelName}`;

/** "author: text", on one line and cut to NOTIFY_BODY_MAX characters. */
export function voiceNotificationBody(author: string, text: string): string {
  const line = `${author}: ${text.replace(/\s+/g, " ").trim() || "Sent an attachment"}`;
  const chars = Array.from(line);
  return chars.length > NOTIFY_BODY_MAX ? `${chars.slice(0, NOTIFY_BODY_MAX - 1).join("").trimEnd()}…` : line;
}

export interface VoiceNotification {
  serverId: string;
  serverName: string;
  channelId: string;
  channelName: string;
  messageId: number;
  /** The author's name. */
  author: string;
  /** The decrypted text, mentions written as names (mentionsToText). */
  text: string;
  /** From the decision: plays the voice mention sound. */
  mentioned: boolean;
  /** Called when the notification is clicked, after the window is brought forward: open Voice mode at the message. */
  onOpen?: () => void;
}

/** The notification group, kept apart from Invid.au's. */
export const voiceNotificationGroup = (serverId: string) => `invid-voice:${serverId}`;

/** Click callbacks by notification id; only the latest few are kept. */
const opens = new Map<number, () => void>();
const OPENS_KEPT = 50;
let nextId = 0x5e000000 + Math.floor(Math.random() * 0x10000) * 0x100;
let listening: Promise<unknown> | undefined;

function bringForward(): void {
  // The tray menu's "Open" command shows, unminimises and focuses the main window.
  void invoke("tray_menu", { action: "open" }).catch(() => undefined);
}

function listenForClicks(): Promise<unknown> {
  listening ??= onAction((event) => {
    const id = event.notification?.id;
    const extra = event.notification?.extra as { invidVoice?: unknown } | undefined;
    if (event.actionId !== "tap" || id === undefined || !extra?.invidVoice) return;
    const open = opens.get(id);
    opens.delete(id);
    bringForward();
    open?.();
  }).catch(() => undefined);
  return listening;
}

async function allowed(): Promise<boolean> {
  return (await isPermissionGranted()) || (await requestPermission()) === "granted";
}

/**
 * Shows a desktop notification for a voice-server message (call it when
 * shouldNotify says to) and plays the voice mention sound for a mention.
 * Uses the same notification plugin as src/app/notify.ts, under its own ids
 * and group; never calls Invid.au or changes its counts.
 */
export async function notifyVoice(notification: VoiceNotification): Promise<void> {
  if (notification.mentioned) playMentionSound();
  await showVoiceNotification({
    title: voiceNotificationTitle(notification.serverName, notification.channelName),
    body: voiceNotificationBody(notification.author, notification.text),
    serverId: notification.serverId,
    tag: String(notification.messageId),
    extra: { channelId: notification.channelId, messageId: notification.messageId },
    onOpen: notification.onOpen,
  });
}

/**
 * The desktop notification for a poke, while the app isn't in front: "ana
 * poked you" and the note. The poke's own sound and pop-up are the app's
 * (pokes.ts); the app's Do Not Disturb holds this back as it does messages.
 */
export async function notifyPoke(poke: { serverId: string; serverName: string; from: string; note: string | null; onOpen?: () => void }): Promise<void> {
  if (appDoNotDisturb()) return;
  const note = poke.note === null ? "" : Array.from(poke.note.replace(/\s+/g, " ").trim()).slice(0, NOTIFY_BODY_MAX).join("");
  await showVoiceNotification({
    title: `${poke.from} poked you`,
    body: note ? `${note}\n${poke.serverName}` : poke.serverName,
    serverId: poke.serverId,
    tag: `poke:${Date.now()}`,
    extra: { poke: true },
    onOpen: poke.onOpen,
  });
}

interface Shown {
  title: string;
  body: string;
  serverId: string;
  /** Unique within the server's group. */
  tag: string;
  extra: Record<string, unknown>;
  onOpen?: () => void;
}

/**
 * Shows a voice-server notification through the same plugin as
 * src/app/notify.ts, under its own ids and group; never calls Invid.au or
 * changes its counts.
 */
async function showVoiceNotification({ title, body, serverId, tag, extra, onOpen }: Shown): Promise<void> {
  try {
    if (isTauri()) {
      await listenForClicks();
      if (!(await allowed())) return;
      nextId = nextId >= 0x7ffffff0 ? 0x5e000000 : nextId + 1;
      const id = nextId;
      if (onOpen) {
        opens.set(id, onOpen);
        if (opens.size > OPENS_KEPT) opens.delete(opens.keys().next().value!);
      }
      sendNotification({ id, title, body, group: voiceNotificationGroup(serverId), extra: { invidVoice: true, serverId, ...extra } });
      return;
    }
    // In a browser (development and tests): the web notification, if allowed.
    if (typeof Notification === "undefined" || Notification.permission !== "granted") return;
    const shown = new Notification(title, { body, tag: `${voiceNotificationGroup(serverId)}:${tag}` });
    shown.onclick = () => {
      window.focus();
      shown.close();
      onOpen?.();
    };
  } catch {
    // A notification that cannot be shown is not worth an error.
  }
}
