import { useEffect, useRef, useState } from "preact/hooks";
import type { Confirm } from "../../components/confirm";
import { addressOf, bookmarkSync, loadBookmarks, removeBookmark, setBookmarkSync, setStartupServer, type Bookmark } from "../../services/voice/bookmarks";
import { serverLabel, useVoice, type VoiceClient, type VoiceState } from "../../services/voice/client";
import type { Ended } from "../../services/voice/state";
import { jumpTo } from "../../services/voice/incoming";
import { loadServerNotifyPrefs, onServerNotifyPrefs, type ServerNotifyPrefs } from "../../services/voice/notifications";
import type { Category, Channel, ChannelKind, Member } from "../../services/voice/types";
import { categoryMenu, channelMenu, memberMenu } from "./menus";
import { act, sameAddress, serverName, type Address } from "./util";

/** A notification asked to open this message; taken by the next `showConnected`. */
let wantedMessage: { channelId: string; messageId: number } | null = null;

/** Asks Voice mode to show a message when it next opens (from a notification). */
export function requestVoiceJump(channelId: string, messageId: number): void {
  wantedMessage = { channelId, messageId };
}

/** The dialog Voice mode has open, if any. */
export type Ask =
  | { kind: "text"; title: string; label: string; action: string; optional?: boolean; maxLength: number; run: (value: string) => Promise<unknown> }
  | { kind: "channel"; channel: Channel }
  /** Creates a channel, or a category; a channel can start in a category. */
  | { kind: "newChannel"; channelKind: ChannelKind | "category"; categoryId?: string | null }
  | { kind: "category"; category: Category }
  | { kind: "info"; member: Member }
  | { kind: "volume"; member: Member }
  | { kind: "files"; channelId: string }
  | { kind: "roles" }
  | { kind: "memberRoles"; member: Member }
  | { kind: "permissions"; channel: Channel }
  | { kind: "bans" };

/** What a saved server's connect starts with: a new certificate the person trusted, or a password they typed. */
export interface ConnectAuth {
  pin?: string;
  password?: string;
}

/** What Voice mode is showing, shared by the sidebar and the main area. */
export interface VoiceUi {
  voice: VoiceClient;
  state: VoiceState;
  saved: Bookmark[];
  /** The server on screen: the connected one or a saved one being looked at. */
  viewed: Bookmark | null;
  /** Whether the server on screen is the one the app is connected or connecting to. */
  here: boolean;
  /** Why the connection to the server on screen ended, until closed; null when it didn't, or it is live again. */
  ended: Ended | null;
  /** The channel whose text is shown. */
  shown: Channel | undefined;
  view(server: Address): void;
  /** Shows the connected server and the channel the person is in. */
  showConnected(): void;
  select(channelId: string): void;
  /** Removes a saved server, disconnecting first when it is the live one; the view moves to the connected or first saved server. */
  forget(server: Bookmark): Promise<void>;
  /**
   * Asks to leave the connected server for good (a confirmation). Leaving
   * drops this person's roles and this computer's keys there, then removes
   * the saved server.
   */
  askLeave(): void;
  /** Asks to remove a saved server (a confirmation), then removes it with `forget`. */
  askRemove(server: Bookmark): void;
  /** Makes a saved server the one connected to when the app opens, or (off) none. */
  setStartup(server: Bookmark, on: boolean): void;
  /** Opens the connect dialog: for a new address, or for a saved server, optionally with a certificate to trust or a password. */
  connect(bookmark?: Bookmark, auth?: ConnectAuth): void;
  ask: Ask | null;
  setAsk(ask: Ask | null): void;
  confirm: Confirm | null;
  setConfirm(confirm: Confirm | null): void;
  connecting: { bookmark?: Bookmark; auth?: ConnectAuth } | null;
  closeConnect(): void;
  /** Joins a voice channel; text channels have no voice to join. */
  join(channel: Channel): void;
  createChannel(kind: ChannelKind | "category", categoryId?: string | null): void;
  /** Puts a person held and dropped (useMemberDrag) in a channel, or out of voice with null. Moving yourself is joining. */
  drop(memberId: number, channelId: string | null): void;
  channelMenu(event: MouseEvent, channel: Channel): void;
  /** A person's menu; `offline` for someone known but not connected (the Members panel), with what works on them. */
  memberMenu(event: MouseEvent, member: Member, offline?: boolean): void;
  categoryMenu(event: MouseEvent, category: Category): void;
  /** Unsent text in each channel's message box, kept while switching channels or modes. */
  drafts: Map<string, string>;
  /** The connected server's notification settings (mutes and levels), kept current; null when not connected. */
  notify: ServerNotifyPrefs | null;
}

/** The state behind Voice mode. One per workspace, so it survives switching to Messages and back. */
export function useVoiceUi(voice: VoiceClient): VoiceUi {
  const state = useVoice(voice);
  const [saved, setSaved] = useState<Bookmark[]>(loadBookmarks);
  useEffect(() => {
    const refresh = () => setSaved(loadBookmarks());
    window.addEventListener("invid-bookmarks", refresh);
    return () => window.removeEventListener("invid-bookmarks", refresh);
  }, []);
  const [viewedAddress, setViewedAddress] = useState<Address | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [ask, setAsk] = useState<Ask | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  // Asked once per account, when there is something to sync. Closing the question leaves it off; Settings turns it on later.
  useEffect(() => {
    if (bookmarkSync() !== null || !loadBookmarks().length) return;
    setBookmarkSync(false);
    setConfirm({
      title: "Sync your saved servers?",
      body: "Invid can keep your saved voice servers on your Invid account, so your other devices show them too. Only their names and addresses are stored. "
        + "Passwords and the certificates you trusted stay on this computer. You can change this in Settings, under Away.",
      label: "Sync",
      run: async () => setBookmarkSync(true),
    });
  }, []);
  const [connecting, setConnecting] = useState<{ bookmark?: Bookmark; auth?: ConnectAuth } | null>(null);
  const drafts = useRef(new Map<string, string>());
  const serverId = state.server?.id;
  const [notify, setNotify] = useState<ServerNotifyPrefs | null>(null);
  useEffect(() => {
    if (!serverId) return setNotify(null);
    setNotify(loadServerNotifyPrefs(serverId));
    return onServerNotifyPrefs((id, prefs) => { if (id === serverId) setNotify(prefs); });
  }, [serverId]);

  // A server is saved, or renamed, when a connection to it opens.
  useEffect(() => setSaved(loadBookmarks()), [state.phase, state.server?.name]);
  // Connecting somewhere puts that server on screen.
  const addressKey = state.address ? addressOf(state.address) : "";
  useEffect(() => {
    if (state.address) setViewedAddress(state.address);
  }, [addressKey]);
  // Follow the person into the channel they join; otherwise keep the choice.
  useEffect(() => {
    if (state.channelId) setSelected(state.channelId);
  }, [state.channelId]);
  // The text side asked to show a message elsewhere (search, pins, a notification): select its channel.
  // A thread opens in its panel beside its parent channel, so the parent is selected.
  useEffect(() => {
    const jump = state.jump;
    if (!jump) return;
    const thread = state.threads[jump.channelId];
    const target = thread?.parentId ?? jump.channelId;
    if (state.channels.some((channel) => channel.id === target)) setSelected(target);
  }, [state.jump?.seq]);
  // Drafts belong to one server's channels.
  useEffect(() => drafts.current.clear(), [addressKey]);

  const live = state.phase !== "idle";
  const target = viewedAddress ?? (live ? state.address : undefined) ?? state.ended?.server ?? saved[0] ?? null;
  const here = live && sameAddress(target, state.address);
  // An ended connection stays on its server's page; other servers show as usual.
  const ended = !here && state.ended && sameAddress(state.ended.server, target) ? state.ended : null;
  const viewed: Bookmark | null = target
    ? saved.find((item) => sameAddress(item, target)) ?? { host: target.host, port: target.port, name: here ? state.server?.name ?? "" : ended?.server.name ?? "" }
    : null;
  const shown = !here ? undefined
    : state.channels.find((channel) => channel.id === selected)
      ?? state.channels.find((channel) => channel.id === state.channelId)
      ?? state.channels.find((channel) => channel.isDefault)
      ?? state.channels[0];

  const me = state.me;
  const join = (channel: Channel) => {
    if (channel.kind !== "voice") return;
    // Joining here takes voice from the account's other device: asked first.
    if (state.voiceElsewhere && channel.id !== state.channelId) {
      setConfirm({
        title: "Move voice to this computer?",
        body: "You're in a voice channel on another device. Joining here makes that device leave its channel.",
        label: "Join here",
        run: () => voice.join(channel.id),
      });
      return;
    }
    act("Couldn't join the channel", voice.join(channel.id));
  };
  const createChannel = (kind: ChannelKind | "category", categoryId?: string | null) => setAsk({ kind: "newChannel", channelKind: kind, categoryId });
  const menus = { voice, state, join, setAsk, setConfirm };
  const forget = async (server: Bookmark) => {
    if (live && sameAddress(server, state.address)) await voice.disconnect();
    // Its ended page goes with it.
    if (state.ended && sameAddress(server, state.ended.server)) voice.dismissEnded();
    removeBookmark(server);
    setSaved(loadBookmarks());
    // With no address chosen the view falls back to the connected server, else the first saved one.
    if (sameAddress(server, target)) setViewedAddress(null);
  };

  return {
    voice, state, saved, viewed, here, ended, shown,
    view: (server) => {
      setViewedAddress({ host: server.host, port: server.port });
      if (sameAddress(server, state.address) && state.channelId) setSelected(state.channelId);
    },
    showConnected: () => {
      if (state.address) setViewedAddress(state.address);
      const wanted = wantedMessage;
      wantedMessage = null;
      // A thread's message opens its parent channel; the text side then opens the thread.
      const target = wanted && (state.channels.some((channel) => channel.id === wanted.channelId) ? wanted.channelId : voice.parentOf(wanted.channelId));
      if (wanted && target) {
        setSelected(target);
        // After the channel is on screen, for the text side to load around the message.
        requestAnimationFrame(() => jumpTo(wanted.channelId, wanted.messageId));
      } else if (state.channelId) setSelected(state.channelId);
    },
    select: setSelected,
    forget,
    askLeave: () => {
      const address = state.address;
      if (!address) return;
      setConfirm({
        title: "Leave server",
        body: `Leave ${serverLabel(state)}? You'll lose your roles, and this computer's encryption keys for this server are deleted. `
          + "You can join again any time by connecting, as a new member; older encrypted messages are only readable again if someone online shares keys.",
        label: "Leave",
        // A refusal throws before anything changes, and the dialog shows it.
        run: async () => {
          await voice.leaveServer();
          const bookmark = saved.find((server) => sameAddress(server, address));
          if (bookmark) await forget(bookmark);
          else setViewedAddress(null);
        },
      });
    },
    askRemove: (server) => {
      const isLive = live && sameAddress(server, state.address);
      setConfirm({
        title: "Remove saved server",
        body: `Remove ${serverName(server)} (${addressOf(server)}) from your saved servers?${isLive ? " You're connected to it now, so you'll be disconnected first." : ""} You can add it again any time with Connect to a server.`,
        label: "Remove",
        run: () => forget(server),
      });
    },
    setStartup: (server, on) => {
      setStartupServer(server, on);
      setSaved(loadBookmarks());
    },
    connect: (bookmark, auth) => setConnecting({ bookmark, auth }),
    ask, setAsk, confirm, setConfirm,
    connecting, closeConnect: () => setConnecting(null),
    join, createChannel,
    channelMenu: (event, channel) => channelMenu(menus, event, channel),
    memberMenu: (event, member, offline) => memberMenu(menus, event, member, offline),
    categoryMenu: (event, category) => categoryMenu(menus, event, category),
    drop: (memberId, channelId) => {
      const member = state.members.find((item) => item.id === memberId);
      if (!member || member.channelId === channelId) return;
      if (channelId && state.channels.find((item) => item.id === channelId)?.kind !== "voice") return;
      if (memberId === me?.id) {
        act(channelId ? "Couldn't join the channel" : "Couldn't leave the channel", channelId ? voice.join(channelId) : voice.leave());
      } else if (voice.can("member.move")) {
        act(`Couldn't move ${member.username}`, voice.move(memberId, channelId));
      }
    },
    drafts: drafts.current,
    notify,
  };
}
