// Events the server sends on the live connection (docs/protocol.md in the
// voice server), applied to the state and handed to the modules they concern.

import type { Typing } from "./away";
import type { Frame } from "./connection";
import type { Commit } from "./e2ee";
import type { KeyManager } from "./keys";
import type { Media } from "./media";
import type { ServerLog } from "./serverLog";
import { playSound } from "./sounds";
import type { StateStore, VoiceState } from "./state";
import type { TextChannels } from "./text";
import type { Channel, CustomEmoji, Me, Member, Quality, TextMessage, VoiceService } from "./types";

export interface EventHost {
  readonly store: StateStore;
  readonly media: Media;
  readonly keys: KeyManager;
  readonly log: ServerLog;
  readonly text: TextChannels;
  readonly typing: Typing;
  notice(title: string, message: string): void;
  /** The server ended the connection on purpose; `notice` says why. */
  end(notice: string): void;
  /** Joins a channel's media with a token the server gave. */
  startMedia(channelId: string, token: string): Promise<void>;
}

const list = <T,>(value: unknown): T[] | null => (Array.isArray(value) ? (value as T[]) : null);

export function applyEvent(host: EventHost, frame: Frame): void {
  const { store, media, keys, log } = host;
  const state = store.state;
  const reason = typeof frame.reason === "string" ? frame.reason : "";
  switch (frame.event) {
    case "channels": {
      const channels = list<Channel>(frame.channels);
      if (!channels) break;
      const known = new Set(channels.map((channel) => channel.id));
      const keep = <T,>(record: Record<string, T>) => Object.fromEntries(Object.entries(record).filter(([id]) => known.has(id)));
      // A change to the voice quality of the channel the person is in applies at once.
      const mine = state.channelId;
      const before = state.channels.find((channel) => channel.id === mine)?.bitrate;
      const after = channels.find((channel) => channel.id === mine)?.bitrate;
      if (after !== undefined && after !== before) void media.setBitrate(after).catch(() => undefined);
      store.set({ channels, text: keep(state.text), unread: keep(state.unread) });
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
      if (!mine?.channelId) keys.forgetVoice();
      store.set({ members, channelId: mine?.channelId ?? null });
      break;
    }
    case "me": {
      const me = frame.me as Me;
      if (me.serverMuted && !state.me?.serverMuted) playSound("server_muted");
      store.set({ me });
      void media.setMayTalk(!me.serverMuted).catch(() => undefined);
      break;
    }
    case "message": {
      const message = frame.message as TextMessage;
      host.typing.stopped(message.channelId, message.author.id);
      host.text.received(message);
      break;
    }
    case "message.updated":
      host.text.updated(frame.message as TextMessage);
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
      if (channelId && typeof frame.token === "string") void host.startMedia(channelId, frame.token).catch(() => undefined);
      else {
        store.set({ channelId: null });
        keys.forgetVoice();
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
        keys.forgetVoice();
        void media.leave();
        if (was === "running") host.notice("Voice is offline", "This server's voice service stopped. Text chat still works.");
      }
      break;
    }
    case "server":
      store.set({ server: frame.server as VoiceState["server"] });
      break;
    case "closing":
      // The socket closes next, and the app reconnects as for any lost connection.
      log.add("people", "link_off", reason ? `The server is closing: ${reason}` : "The server is closing");
      host.notice("The server is restarting", reason || "It is shutting down or restarting. The app will reconnect.");
      break;
    case "kicked":
      playSound("kicked");
      host.end(reason ? `You were kicked: ${reason}` : "You were kicked from the server.");
      break;
    case "banned":
      host.end(reason ? `You were banned: ${reason}` : "You were banned from the server.");
      break;
    case "replaced":
      host.end("You connected to this server from somewhere else.");
      break;
    default:
      break;
  }
}
