// Events the server sends on the live connection (docs/protocol.md in the
// voice server), applied to the state and handed to the modules they concern.

import type { Typing } from "./away";
import type { Frame } from "./connection";
import type { Commit } from "./e2ee";
import type { KeyManager } from "./keys";
import type { Media } from "./media";
import type { Pokes } from "./pokes";
import type { ServerLog } from "./serverLog";
import { safeRole } from "./permissions";
import { playSound } from "./sounds";
import type { Ended, StateStore, VoiceState } from "./state";
import type { TextChannels } from "./text";
import type { Threads } from "./threads";
import { cleanKnownMember, withKnownMember, withLeavers, withoutKnownMember } from "./userList";
import type { Ban, Category, Channel, CustomEmoji, KnownMember, Me, Member, Override, Quality, Role, TextMessage, Thread, VoiceService } from "./types";

export interface EventHost {
  readonly store: StateStore;
  readonly media: Media;
  readonly keys: KeyManager;
  readonly log: ServerLog;
  readonly text: TextChannels;
  readonly threads: Threads;
  readonly typing: Typing;
  readonly pokes: Pokes;
  notice(title: string, message: string): void;
  /**
   * The server ended the connection on purpose. `message` is the reason given
   * (or what was refused, for "gave_up"); `code` names it for a connect in progress.
   */
  end(kind: Ended["kind"], message: string, code?: string): void;
  /** The server said it is closing (restarting or shutting down), with its message or "". */
  closing(message: string): void;
  /** Our member.leave went through: stop reconnecting to this server before its close arrives. */
  left(): void;
  /** Keeps a change to the known members to apply over a `member.list` being fetched, if one is. */
  holdKnownChange(change: (known: KnownMember[]) => KnownMember[]): void;
  /** Online removals awaiting the server's batched presence update. */
  forgotten: Set<number>;
  /** Fetches the known members again from the start, when the server says too much changed to send one by one. */
  refreshKnown(): void;
  /** Joins a channel's media with a token the server gave. */
  startMedia(channelId: string): Promise<void>;
  /** A channel.join of this device's in flight: until it answers, the member list may already show it there. */
  readonly joining: boolean;
}

export const list = <T,>(value: unknown): T[] | null => (Array.isArray(value) ? (value as T[]) : null);
/** The strings in a list the server sent, or null when it isn't a list. */
export const strings = (value: unknown): string[] | null => list<unknown>(value)?.filter((item): item is string => typeof item === "string") ?? null;

export function applyEvent(host: EventHost, frame: Frame): void {
  const { store, media, keys, log } = host;
  const state = store.state;
  const reason = typeof frame.reason === "string" ? frame.reason : "";
  switch (frame.event) {
    case "channels": {
      const channels = list<Channel>(frame.channels);
      if (!channels) break;
      // Threads are not in the list; their text stays while they do.
      const known = new Set([...channels.map((channel) => channel.id), ...Object.keys(state.threads)]);
      const keep = <T,>(record: Record<string, T>) => Object.fromEntries(Object.entries(record).filter(([id]) => known.has(id)));
      store.set({ channels, text: keep(state.text), unread: keep(state.unread), overrides: keep(state.overrides) });
      break;
    }
    case "categories": {
      const categories = list<Category>(frame.categories);
      if (categories) store.set({ categories });
      break;
    }
    case "roles": {
      const roles = list<Role>(frame.roles);
      if (roles) store.set({ roles: roles.map(safeRole) });
      break;
    }
    case "overrides": {
      const overrides = list<Override>(frame.overrides);
      if (typeof frame.channelId === "string" && overrides) store.set({ overrides: { ...state.overrides, [frame.channelId]: overrides } });
      break;
    }
    case "permissions":
      if (frame.permissions && typeof frame.permissions === "object") store.set({ channelPermissions: frame.permissions as Record<string, string[]> });
      break;
    case "bans": {
      const bans = list<Ban>(frame.bans);
      if (bans) store.set({ bans });
      break;
    }
    case "member.known": {
      // Until the Members panel has loaded the list, its fetch brings this person
      // too; one arriving during the fetch is applied over it.
      const member = cleanKnownMember(frame.member);
      if (!member) break;
      host.forgotten.delete(member.userId);
      const change = (known: KnownMember[]) => withKnownMember(known, member);
      host.holdKnownChange(change);
      if (state.knownMembers) store.set({ knownMembers: change(state.knownMembers) });
      break;
    }
    case "member.forgotten": {
      // Someone was banned or left the server: no longer among the people it knows.
      const userId = frame.userId;
      if (typeof userId !== "number") break;
      // The server batches presence after the ban. Preserve the old presence
      // for leave sounds and logs, but do not recreate an offline entry.
      if (state.members.some((member) => member.id === userId)) host.forgotten.add(userId);
      const change = (known: KnownMember[]) => withoutKnownMember(known, userId);
      host.holdKnownChange(change);
      if (state.knownMembers) store.set({ knownMembers: change(state.knownMembers) });
      break;
    }
    case "member.refresh":
      // Many people's roles changed at once: the server asks for the list to be fetched again.
      if (state.knownMembers) host.refreshKnown();
      break;
    case "read":
      if (typeof frame.channelId === "string") {
        store.set({ reads: { ...state.reads, [frame.channelId]: { lastReadId: Number(frame.lastReadId) || 0, mentions: Number(frame.mentions) || 0 } } });
      }
      break;
    case "voice.elsewhere": {
      // Voice moved to another of this person's devices; this one is out of it.
      const channelId = typeof frame.channelId === "string" ? frame.channelId : null;
      log.add("moves", "devices", "Voice moved to your other device");
      store.set({ channelId: null, voiceElsewhere: channelId, speaking: [], shares: [], share: null });
      void media.leave();
      break;
    }
    case "too_many_devices": {
      const message = typeof frame.message === "string" && frame.message
        ? frame.message
        : `You can be connected from up to ${Number(frame.max) || 5} devices at once. Disconnect one first.`;
      host.end("gave_up", message, "too_many_devices");
      break;
    }
    case "typing":
      if (typeof frame.channelId === "string" && typeof frame.userId === "number") host.typing.someone(frame.channelId, frame.userId);
      break;
    case "quality": {
      const quality: VoiceState["quality"] = {};
      for (const entry of list<Quality & { id: number }>(frame.members) ?? []) quality[entry.id] = { ping: entry.ping, loss: entry.loss };
      store.set({ quality });
      break;
    }
    case "emojis":
      store.set({ emojis: list<CustomEmoji>(frame.emojis) ?? [] });
      break;
    case "files": {
      const channelId = String(frame.channelId);
      log.add("files", "folder", `Files changed in ${log.channelName(channelId)}`);
      store.set({ filesChanged: { ...state.filesChanged, [channelId]: (state.filesChanged[channelId] ?? 0) + 1 } });
      break;
    }
    case "presence": {
      const members = list<Member>(frame.members);
      if (!members) break;
      const mine = members.find((member) => member.id === state.me?.id);
      // People arriving in or leaving the channel this person stays in.
      const here = state.channelId;
      if (here && mine?.channelId === here) {
        const inside = (people: Member[]) => new Set(people.filter((member) => member.channelId === here && member.id !== mine.id).map((member) => member.id));
        const before = inside(state.members);
        const after = inside(members);
        if ([...after].some((id) => !before.has(id))) playSound("user_joined");
        else if ([...before].some((id) => !after.has(id))) playSound("user_left");
      }
      log.presence(state.members, members);
      // A person with several devices is listed once, in the channel of the
      // device in voice. That may be another device, so presence only ever
      // takes this one out of voice; joining, moves and voice.elsewhere put it in.
      // Listed in voice while this device is in none and isn't joining: the
      // other device is (the server tells only a device in voice, by voice.elsewhere).
      const elsewhere = mine?.channelId && mine.channelId !== state.channelId && (state.voiceElsewhere || (!state.channelId && !host.joining))
        ? mine.channelId : null;
      // Whoever just disconnected was last seen now; the server sends no `member.known` for that.
      const knownMembers = state.knownMembers && withLeavers(state.knownMembers, state.members, members, Date.now(), host.forgotten);
      for (const id of host.forgotten) if (!members.some((member) => member.id === id)) host.forgotten.delete(id);
      store.set({ members, knownMembers, channelId: mine?.channelId ? state.channelId : null, voiceElsewhere: elsewhere });
      break;
    }
    case "me": {
      const me = frame.me as Me;
      if (me.serverMuted && !state.me?.serverMuted) playSound("server_muted");
      store.set({ me });
      break;
    }
    case "poke":
      void host.pokes.received(frame);
      break;
    case "message": {
      const message = frame.message as TextMessage;
      host.typing.stopped(message.channelId, message.author.id);
      host.text.received(message);
      break;
    }
    case "pins":
      if (typeof frame.channelId === "string") host.text.pinsChanged(frame.channelId);
      break;
    case "thread":
      host.threads.changed(frame.thread as Thread);
      break;
    case "thread.deleted":
      if (typeof frame.threadId === "string") host.threads.deleted(frame.threadId);
      break;
    case "message.updated":
      host.text.updated(frame.message as TextMessage, frame.edited === true);
      break;
    case "devices":
      void keys.setDevices(frame.devices).then(() => {
        store.set({ myDevices: keys.ownDevices() });
        host.text.devicesChanged();
      }).catch(() => undefined);
      break;
    case "history":
      keys.setHistory(frame.history ?? null);
      break;
    case "e2ee.commit":
      void keys.commit(frame.commit as Commit).catch(() => undefined);
      break;
    case "e2ee.need":
      void keys.need(String(frame.channelId), String(frame.device), frame.epochs as number[]).catch(() => undefined);
      break;
    case "e2ee.rekey":
      void keys.rekey(String(frame.scope), String(frame.channelId), Number(frame.epoch), frame.devices as string[]).catch(() => undefined);
      break;
    case "moved": {
      const channelId = typeof frame.channelId === "string" ? frame.channelId : null;
      if (reason) host.notice(channelId ? "You were moved" : "You were removed from the channel", reason);
      log.add("moves", "swap_horiz", channelId ? `You were moved to ${log.channelName(channelId)}${reason ? `: ${reason}` : ""}` : `You were removed from the channel${reason ? `: ${reason}` : ""}`);
      playSound("moved");
      if (channelId) {
        // The server sends this before the presence that shows the move, so
        // this person's own place is set here: media starts on it.
        const me = state.me?.id;
        store.set({ members: state.members.map((member) => (member.id === me ? { ...member, channelId } : member)) });
        void host.startMedia(channelId).catch(() => undefined);
      }
      else {
        store.set({ channelId: null });
        void media.leave();
      }
      break;
    }
    case "voice": {
      const service = frame.voice as VoiceService;
      const was = state.service;
      store.set({ service });
      if (service !== "running") {
        store.set({ channelId: null });
        void media.leave();
        if (was === "running") log.add("status", "volume_off", "The server's voice service stopped. Text chat still works.");
      }
      break;
    }
    case "server":
      store.set({ server: frame.server as VoiceState["server"] });
      break;
    case "closing":
      // The socket closes next, and the app reconnects as for any lost connection.
      log.add("people", "link_off", reason ? `The server is closing: ${reason}` : "The server is closing");
      host.closing(reason);
      break;
    case "kicked":
      playSound("kicked");
      host.end("kicked", reason);
      break;
    case "banned":
      host.end("banned", reason);
      break;
    case "left":
      // Our own member.leave went through: the close that follows must not
      // reconnect. leaveServer then deletes the keys and ends the connection.
      host.left();
      break;
    case "replaced":
      // Only a connection of the same device (another window, or a reconnect elsewhere) replaces this one.
      host.end("replaced", "");
      break;
    default:
      break;
  }
}
