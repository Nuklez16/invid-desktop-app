import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { openSite, profilePath } from "../../app/native";
import { ConfirmDialog, type Confirm } from "../../components/confirm";
import { copyText, editEntries, openMenu, type MenuEntry } from "../../components/contextMenu";
import { clockTime, dayLabel, sameDay } from "../../components/time";
import { toast, toastError } from "../../components/toast";
import { Avatar, Dialog, EmptyState, errorMessage, Icon, IconButton, Spinner, useDismiss } from "../../components/ui";
import { addressOf, loadBookmarks, loadVoicePrefs, removeBookmark, saveVoicePrefs, type Bookmark } from "../../services/voice/bookmarks";
import { VoiceSettings } from "./VoiceSettings";
import { serverLabel, useVoice, type VoiceClient, type VoiceState } from "../../services/voice/client";
import type { ScreenShare } from "../../services/voice/media";
import type { Channel, ChannelFile, ChannelKind, Member, MemberInfo, TextMessage } from "../../services/voice/types";
import { ConnectDialog } from "./Connections";
import {
  AttachmentView, EmojiPicker, emojiMatches, FAILED_TEXT, Gallery, Lightbox, MessageTools, nameColor, PendingTray, qualityText, ReactionPicker, Reactions,
  ReplyPreview, RichText, ServerLogPanel, shownAttachments, Signal, signalLevel, textOf, TypingLine, unseen, WAITING_TEXT,
  type Pending,
} from "./Chat";
import type { MediaItem } from "../../services/voice/types";

const iso = (at: number) => new Date(at).toISOString();
/** The drag type for a person being moved between channels. */
const MEMBER_DRAG = "application/x-invid-voice-member";
const act = (title: string, work: Promise<unknown>) => void work.catch((failure) => toastError(title, failure));

/** A glyph with a line through it: the icon subset has no "off" microphone. */
export function OffIcon({ name, size }: { name: string; size?: number }) {
  return <span class="icon-off"><Icon name={name} size={size} /></span>;
}

/** Two letters to stand for a server: the initials of its name, or the start of its address. */
export function serverInitials(name: string): string {
  const words = name.split(/[^A-Za-z0-9]+/).filter(Boolean);
  const letters = words.length > 1 && !/^\d/.test(words[0]) ? words[0][0] + words[1][0] : (words[0] ?? "?").slice(0, 2);
  return letters.toUpperCase();
}

type Address = { host: string; port: number };
const sameAddress = (a: Address | undefined | null, b: Address | undefined | null) =>
  Boolean(a && b) && a!.host.toLowerCase() === b!.host.toLowerCase() && a!.port === b!.port;

type Ask =
  | { kind: "text"; title: string; label: string; action: string; optional?: boolean; maxLength: number; run: (value: string) => Promise<unknown> }
  | { kind: "channel"; channel: Channel }
  | { kind: "newChannel"; channelKind: ChannelKind }
  | { kind: "settings" }
  | { kind: "info"; member: Member }
  | { kind: "volume"; member: Member }
  | { kind: "files"; channelId: string };

/** What Voice mode is showing, shared by the sidebar and the main area. */
export interface VoiceUi {
  voice: VoiceClient;
  state: VoiceState;
  saved: Bookmark[];
  /** The server on screen: the connected one or a saved one being looked at. */
  viewed: Bookmark | null;
  /** Whether the server on screen is the one the app is connected or connecting to. */
  here: boolean;
  /** The channel whose text is shown. */
  shown: Channel | undefined;
  view(server: Address): void;
  /** Shows the connected server and the channel the person is in. */
  showConnected(): void;
  select(channelId: string): void;
  forget(server: Bookmark): void;
  /** Opens the connect dialog: for a new address, or for a saved server. */
  connect(bookmark?: Bookmark): void;
  ask: Ask | null;
  setAsk(ask: Ask | null): void;
  confirm: Confirm | null;
  setConfirm(confirm: Confirm | null): void;
  connecting: { bookmark?: Bookmark } | null;
  closeConnect(): void;
  /** Joins a voice channel; text channels have no voice to join. */
  join(channel: Channel): void;
  createChannel(kind?: ChannelKind): void;
  openFiles(channel: Channel): void;
  /** Puts a dragged person in a channel, or out of voice with null. Moving yourself is joining. */
  drop(memberId: number, channelId: string | null): void;
  channelMenu(event: MouseEvent, channel: Channel): void;
  memberMenu(event: MouseEvent, member: Member): void;
  serverMenu(event: MouseEvent): void;
}

/** The state behind Voice mode. One per workspace, so it survives switching to Messages and back. */
export function useVoiceUi(voice: VoiceClient): VoiceUi {
  const state = useVoice(voice);
  const [saved, setSaved] = useState<Bookmark[]>(loadBookmarks);
  const [viewedAddress, setViewedAddress] = useState<Address | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [ask, setAsk] = useState<Ask | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [connecting, setConnecting] = useState<{ bookmark?: Bookmark } | null>(null);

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

  const live = state.phase !== "idle";
  const target = viewedAddress ?? (live ? state.address : undefined) ?? saved[0] ?? null;
  const here = live && sameAddress(target, state.address);
  const viewed: Bookmark | null = target
    ? saved.find((item) => sameAddress(item, target)) ?? { host: target.host, port: target.port, name: here ? state.server?.name ?? "" : "" }
    : null;
  const shown = !here ? undefined
    : state.channels.find((channel) => channel.id === selected)
      ?? state.channels.find((channel) => channel.id === state.channelId)
      ?? state.channels.find((channel) => channel.isDefault)
      ?? state.channels[0];

  const me = state.me;
  const manage = voice.can("channel.manage");
  const join = (channel: Channel) => {
    if (channel.kind === "voice") act("Couldn't join the channel", voice.join(channel.id));
  };
  /** Silences or restores one person for this person alone. */
  const hear = (userId: number, muted: boolean) => {
    const prefs = loadVoicePrefs();
    saveVoicePrefs({ ...prefs, mutedUsers: muted ? [...prefs.mutedUsers, userId] : prefs.mutedUsers.filter((id) => id !== userId) });
  };
  const createChannel = (kind: ChannelKind = "voice") => setAsk({ kind: "newChannel", channelKind: kind });

  function channelMenu(event: MouseEvent, channel: Channel) {
    const voiced = channel.kind === "voice";
    // The sidebar lists each kind in its own section, so moving swaps with the neighbour of the same kind.
    const siblings = state.channels.filter((item) => item.kind === channel.kind);
    const index = siblings.indexOf(channel);
    const reorder = (by: number) => {
      const ids = state.channels.map((item) => item.id);
      const from = ids.indexOf(channel.id);
      const to = ids.indexOf(siblings[index + by].id);
      [ids[from], ids[to]] = [ids[to], ids[from]];
      act("Couldn't move the channel", voice.reorderChannels(ids));
    };
    openMenu(event, [
      voiced && (state.channelId === channel.id
        ? { icon: "logout", label: "Leave channel", run: () => act("Couldn't leave the channel", voice.leave()) }
        : { icon: "volume_up", label: "Join channel", disabled: state.service !== "running", run: () => join(channel) }),
      { icon: "folder", label: "Files", run: () => setAsk({ kind: "files", channelId: channel.id }) },
      "rule",
      manage && { icon: "edit", label: "Edit channel", run: () => setAsk({ kind: "channel", channel }) },
      manage && index > 0 && { icon: "arrow_upward", label: "Move up", run: () => reorder(-1) },
      manage && index < siblings.length - 1 && { icon: "arrow_downward", label: "Move down", run: () => reorder(1) },
      manage && voiced && !channel.isDefault && { icon: "star", label: "Make default channel", run: () => act("Couldn't change the default channel", voice.updateChannel(channel.id, { isDefault: true })) },
      manage && !channel.isDefault && {
        icon: "delete",
        label: "Delete channel",
        danger: true,
        run: () => setConfirm({
          title: "Delete channel",
          body: `Delete ${channel.name} and its text history? Anyone inside is moved out.`,
          label: "Delete",
          run: () => voice.deleteChannel(channel.id),
        }),
      },
    ]);
  }

  function memberMenu(event: MouseEvent, member: Member) {
    const self = member.id === me?.id;
    const reason = (title: string, action: string, run: (value: string) => Promise<unknown>) =>
      setAsk({ kind: "text", title, label: "Reason (optional)", action, optional: true, maxLength: 200, run });
    openMenu(event, [
      { icon: "info", label: "Client info", run: () => setAsk({ kind: "info", member }) },
      { icon: "person", label: "View profile", run: () => openSite(profilePath(member.id)) },
      member.id !== me?.id && (loadVoicePrefs().mutedUsers.includes(member.id)
        ? { icon: "volume_up", label: "Unmute for me", run: () => hear(member.id, false) }
        : { icon: "volume_off", label: "Mute for me", run: () => hear(member.id, true) }),
      member.id !== me?.id && { icon: "tune", label: "Volume", run: () => setAsk({ kind: "volume", member }) },
      self && (state.away
        ? { icon: "schedule", label: "Come back", run: () => voice.setAway(false) }
        : { icon: "schedule", label: "Set away", run: () => setAsk({ kind: "text", title: "Set away", label: "Away message (optional)", action: "Go away", optional: true, maxLength: 80, run: async (message) => voice.setAway(true, message) }) }),
      "rule",
      !self && voice.can("member.move") && Boolean(state.channelId) && member.channelId !== state.channelId && {
        icon: "swap_horiz", label: "Move to my channel", run: () => act("Couldn't move them", voice.move(member.id, state.channelId)),
      },
      !self && voice.can("member.move") && Boolean(member.channelId) && {
        icon: "logout", label: "Remove from channel", run: () => act("Couldn't move them", voice.move(member.id, null)),
      },
      voice.can("member.mute") && {
        icon: "mic",
        label: member.serverMuted ? "Remove server mute" : "Server mute",
        run: () => act("Couldn't change the mute", voice.serverMute(member.id, !member.serverMuted)),
      },
      voice.can("role.grant") && {
        icon: "shield",
        label: member.admin ? "Remove admin" : "Make admin",
        run: () => act("Couldn't change the role", voice.setAdmin(member.id, !member.admin)),
      },
      "rule",
      !self && voice.can("member.kick") && {
        icon: "person_remove", label: "Kick", danger: true, run: () => reason(`Kick ${member.username}`, "Kick", (value) => voice.kick(member.id, value)),
      },
      !self && voice.can("member.ban") && {
        icon: "block", label: "Ban", danger: true, run: () => reason(`Ban ${member.username}`, "Ban", (value) => voice.ban(member.id, value)),
      },
    ]);
  }

  const serverMenu = (event: MouseEvent) => openMenu(event, [
    me && !me.admin && {
      icon: "verified_user",
      label: "Use privilege key",
      run: () => setAsk({
        kind: "text", title: "Use privilege key", label: "Privilege key", action: "Redeem", maxLength: 64,
        run: async (key) => {
          await voice.redeemKey(key);
          toast("You're an admin", `You can now manage ${serverLabel(state)}.`);
        },
      }),
    },
    manage && { icon: "add", label: "Create channel", run: () => createChannel() },
    { icon: "settings", label: "Voice settings", run: () => setAsk({ kind: "settings" }) },
    "rule",
    { icon: "link_off", label: "Disconnect", danger: true, run: () => void voice.disconnect() },
  ]);

  return {
    voice, state, saved, viewed, here, shown,
    view: (server) => {
      setViewedAddress({ host: server.host, port: server.port });
      if (sameAddress(server, state.address) && state.channelId) setSelected(state.channelId);
    },
    showConnected: () => {
      if (state.address) setViewedAddress(state.address);
      if (state.channelId) setSelected(state.channelId);
    },
    select: setSelected,
    forget: (server) => {
      removeBookmark(server);
      setSaved(loadBookmarks());
      if (sameAddress(server, viewedAddress)) setViewedAddress(null);
    },
    connect: (bookmark) => setConnecting({ bookmark }),
    ask, setAsk, confirm, setConfirm,
    connecting, closeConnect: () => setConnecting(null),
    join, createChannel, channelMenu, memberMenu, serverMenu,
    openFiles: (channel) => setAsk({ kind: "files", channelId: channel.id }),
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
  };
}

const nameOf = (server: Bookmark) => server.name || addressOf(server);

/** Voice mode's sidebar: the server on screen, a switcher for saved servers, and its channels and people. */
export function VoiceSidebar({ ui }: { ui: VoiceUi }) {
  const { voice, state, viewed, here, shown } = ui;
  const [switcher, setSwitcher] = useState(false);
  useDismiss(switcher, () => setSwitcher(false));
  const connected = here && state.phase === "connected" && Boolean(state.me);
  const name = here ? serverLabel(state) : viewed ? nameOf(viewed) : "Voice servers";
  const address = viewed ? addressOf(viewed) : "";
  const sub = !viewed ? "No saved servers yet"
    : connected ? `${state.members.length} online${state.service !== "running" ? " · voice is offline" : ""} · ${address}`
      : here ? `${state.phase === "reconnecting" ? "Reconnecting…" : "Connecting…"} · ${address}`
        : `Saved server · ${address}`;
  const pick = (action: () => void) => () => {
    setSwitcher(false);
    action();
  };
  const outside = connected ? state.members.filter((member) => !member.channelId) : [];
  // Discord's layout: text channels first, then voice channels with their people.
  const textChannels = state.channels.filter((channel) => channel.kind === "text");
  const voiceChannels = state.channels.filter((channel) => channel.kind === "voice");
  const manage = voice.can("channel.manage");
  // Dragging a person onto a channel moves them there: anyone for themselves, an admin for others.
  const mayMove = voice.can("member.move");
  const [dragOver, setDragOver] = useState<string | null>(null);
  const dropTarget = (key: string, channelId: string | null) => ({
    onDragOver: (event: DragEvent) => {
      if (!event.dataTransfer?.types.includes(MEMBER_DRAG)) return;
      event.preventDefault();
      event.dataTransfer.dropEffect = "move";
      if (dragOver !== key) setDragOver(key);
    },
    onDragLeave: (event: DragEvent) => {
      if (!(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node | null)) setDragOver(null);
    },
    onDrop: (event: DragEvent) => {
      const id = Number(event.dataTransfer?.getData(MEMBER_DRAG));
      setDragOver(null);
      if (!id) return;
      event.preventDefault();
      ui.drop(id, channelId);
    },
  });

  return (
    <>
      <header class="vserver" data-popover>
        <button type="button" class="vserver__switch" aria-expanded={switcher} aria-haspopup="menu" title="Switch server" onClick={() => setSwitcher(!switcher)}>
          <span class="vtile">
            {viewed ? serverInitials(name) : <Icon name="lan" size={18} />}
            {here && <span class={`vtile__dot${connected ? "" : " is-waiting"}`} />}
          </span>
          <span class="vserver__text">
            <span class="vserver__name"><strong>{name}</strong><Icon name="unfold_more" size={18} /></span>
            <small>{sub}</small>
          </span>
        </button>
        <IconButton icon="settings" label="Voice settings" size="md" onClick={() => ui.setAsk({ kind: "settings" })} />
        {connected && <IconButton icon="more_horiz" label="Server menu" size="md" onClick={ui.serverMenu} />}
        {switcher && (
          <div class="popover vswitcher" role="menu" aria-label="Voice servers">
            {ui.saved.length > 0 && <p class="vswitcher__label overline">Saved servers</p>}
            {ui.saved.map((server) => {
              const isLive = state.phase !== "idle" && sameAddress(server, state.address);
              return (
                <button
                  type="button"
                  role="menuitem"
                  key={addressOf(server)}
                  class="vswitcher__server"
                  onClick={pick(() => ui.view(server))}
                  onContextMenu={(event) => openMenu(event, [{
                    icon: "delete",
                    label: "Remove from saved servers",
                    danger: true,
                    disabled: isLive,
                    run: () => ui.forget(server),
                  }])}
                >
                  <span class="vtile vtile--sm">{serverInitials(nameOf(server))}</span>
                  <span class="vswitcher__text"><strong>{nameOf(server)}</strong><small>{addressOf(server)}</small></span>
                  {isLive && <span class="vswitcher__live">{state.phase === "connected" ? "Connected" : "Connecting"}</span>}
                  {sameAddress(server, viewed) && <Icon name="check" size={16} class="vswitcher__check" />}
                </button>
              );
            })}
            {ui.saved.length > 0 && <span class="menu__rule" />}
            <button type="button" role="menuitem" class="menu__item" onClick={pick(() => ui.connect())}>
              <Icon name="add" size={18} />Connect to a server…
            </button>
          </div>
        )}
      </header>

      {connected ? (
        <nav class="vchannels" aria-label="Channels">
          {(textChannels.length > 0 || manage) && (
            <div class="vchannels__head">
              <span class="overline">Text channels</span>
              {manage && <IconButton icon="add" label="Create text channel" iconSize={18} onClick={() => ui.createChannel("text")} />}
            </div>
          )}
          {textChannels.map((channel) => {
            const unread = shown?.id === channel.id ? 0 : state.unread[channel.id] ?? 0;
            // No drop target: nobody can be put in a channel without voice.
            return (
              <div class="channel" key={channel.id}>
                <button
                  type="button"
                  class={`channel__row${shown?.id === channel.id ? " is-selected" : ""}${unread > 0 ? " is-unread" : ""}`}
                  aria-current={shown?.id === channel.id ? "true" : undefined}
                  title={channel.topic ? `${channel.name}: ${channel.topic}` : channel.name}
                  onClick={() => ui.select(channel.id)}
                  onContextMenu={(event) => ui.channelMenu(event, channel)}
                >
                  <Icon name="tag" size={18} />
                  <span class="channel__name">{channel.name}</span>
                  {unread > 0 && <span class="count count--square" aria-label={`${unread} unread`}>{unread > 99 ? "99+" : unread}</span>}
                </button>
              </div>
            );
          })}
          <div class={`vchannels__head${textChannels.length > 0 || manage ? " vchannels__head--next" : ""}`}>
            <span class="overline">Voice channels</span>
            {manage && <IconButton icon="add" label="Create voice channel" iconSize={18} onClick={() => ui.createChannel("voice")} />}
          </div>
          {voiceChannels.map((channel) => {
            const inside = state.members.filter((member) => member.channelId === channel.id);
            const mine = state.channelId === channel.id;
            const unread = state.unread[channel.id] ?? 0;
            return (
              <div class={`channel${dragOver === channel.id ? " is-drop" : ""}`} key={channel.id} {...dropTarget(channel.id, channel.id)}>
                <button
                  type="button"
                  class={`channel__row${shown?.id === channel.id ? " is-selected" : ""}${mine ? " is-mine" : ""}`}
                  aria-current={shown?.id === channel.id ? "true" : undefined}
                  title={mine ? channel.name : `${channel.name}: double-click to join`}
                  onClick={() => ui.select(channel.id)}
                  onDblClick={() => { if (!mine) ui.join(channel); }}
                  onContextMenu={(event) => ui.channelMenu(event, channel)}
                >
                  <Icon name="volume_up" size={18} />
                  <span class="channel__name">{channel.name}</span>
                  {channel.isDefault && <span class="channel__default" title="Default channel"><Icon name="star" size={14} /></span>}
                  {unread > 0 && shown?.id !== channel.id && <span class="count count--square" aria-label={`${unread} unread`}>{unread > 99 ? "99+" : unread}</span>}
                </button>
                {inside.length > 0 && (
                  <ul class="channel__members">
                    {inside.map((member) => (
                      <MemberRow key={member.id} member={member} self={member.id === state.me?.id} draggable={mayMove || member.id === state.me?.id} speaking={mine && state.speaking.includes(member.id)} quality={state.quality[member.id]} keysChanged={state.keysChanged.includes(member.id)} onMenu={ui.memberMenu} />
                    ))}
                  </ul>
                )}
              </div>
            );
          })}
          {outside.length > 0 && (
            <div class={`channel${dragOver === "outside" ? " is-drop" : ""}`} {...dropTarget("outside", null)}>
              <p class="channel__label overline">Not in a channel</p>
              <ul class="channel__members">
                {outside.map((member) => <MemberRow key={member.id} member={member} self={member.id === state.me?.id} draggable={mayMove || member.id === state.me?.id} speaking={false} quality={state.quality[member.id]} keysChanged={state.keysChanged.includes(member.id)} onMenu={ui.memberMenu} />)}
              </ul>
            </div>
          )}
        </nav>
      ) : (
        <div class="vchannels vchannels--empty">
          <span class="overline">{here ? (state.phase === "reconnecting" ? "Reconnecting" : "Connecting") : "Not connected"}</span>
          <span>Channels and people show once you connect.</span>
        </div>
      )}
    </>
  );
}

/** Voice mode's main area: the selected channel's text, or a way to connect. */
export function VoiceMain({ ui }: { ui: VoiceUi }) {
  const { voice, state, viewed, here, shown } = ui;
  const connected = here && state.phase === "connected" && Boolean(state.me);
  const elsewhere = state.phase !== "idle" && !here;

  let body;
  if (!viewed) {
    body = (
      <section class="thread thread--empty">
        <EmptyState icon="lan" title="No voice server yet" sub="Connect to a self-hosted voice server by its address to talk, chat and share your screen." />
        <button type="button" class="button button--primary" onClick={() => ui.connect()}><Icon name="add" size={18} />Connect to a server</button>
      </section>
    );
  } else if (!here) {
    body = (
      <section class="thread thread--empty" aria-label={nameOf(viewed)}>
        <div class="vconnect">
          <span class="vtile vtile--lg">{serverInitials(nameOf(viewed))}</span>
          <span class="vconnect__text"><strong>{nameOf(viewed)}</strong><small>{addressOf(viewed)}</small></span>
          {elsewhere && <p>You can be on one server at a time. Connecting here leaves <strong>{serverLabel(state)}</strong>.</p>}
          <button type="button" class="button button--primary button--block" onClick={() => ui.connect(viewed)}><Icon name="link" size={18} />Connect</button>
        </div>
      </section>
    );
  } else if (!connected) {
    body = (
      <section class="thread thread--empty">
        <Spinner label={state.phase === "reconnecting" ? `Reconnecting to ${serverLabel(state)}` : `Connecting to ${serverLabel(state)}`} />
        <button type="button" class="button button--ghost" onClick={() => void voice.disconnect()}>Cancel</button>
      </section>
    );
  } else {
    body = (
      <section class="pane voice" aria-label={serverLabel(state)}>
        {shown ? (
          <ChannelPane key={shown.id} voice={voice} state={state} channel={shown} onJoin={() => ui.join(shown)} onFiles={() => ui.openFiles(shown)} onConfirm={ui.setConfirm} />
        ) : (
          <div class="voice__main"><EmptyState icon="volume_up" title="No channels yet" sub="An admin can create the first one." /></div>
        )}
      </section>
    );
  }

  return (
    <>
      {body}
      {ui.ask?.kind === "text" && <TextDialog ask={ui.ask} onClose={() => ui.setAsk(null)} />}
      {ui.ask?.kind === "channel" && <ChannelDialog voice={voice} channel={ui.ask.channel} onClose={() => ui.setAsk(null)} />}
      {ui.ask?.kind === "newChannel" && (
        <ChannelDialog
          voice={voice}
          kind={ui.ask.channelKind}
          onClose={() => ui.setAsk(null)}
          onCreated={(channel) => { if (channel.kind === "text") ui.select(channel.id); }}
        />
      )}
      {ui.ask?.kind === "settings" && <VoiceSettings voice={voice} onClose={() => ui.setAsk(null)} />}
      {ui.ask?.kind === "volume" && <VolumeDialog member={ui.ask.member} onClose={() => ui.setAsk(null)} />}
      {ui.ask?.kind === "info" && <ClientInfoDialog voice={voice} state={state} member={ui.ask.member} onConfirm={ui.setConfirm} onClose={() => ui.setAsk(null)} />}
      {ui.ask?.kind === "files" && <FilesDialog voice={voice} state={state} channelId={ui.ask.channelId} onConfirm={ui.setConfirm} onClose={() => ui.setAsk(null)} />}
      {ui.confirm && <ConfirmDialog confirm={ui.confirm} onClose={() => ui.setConfirm(null)} />}
      {ui.connecting && (
        <ConnectDialog voice={voice} bookmark={ui.connecting.bookmark} onClose={ui.closeConnect} onConnected={ui.closeConnect} />
      )}
    </>
  );
}

function MemberRow({ member, self, draggable, speaking, quality, keysChanged, onMenu }: { member: Member; self: boolean; draggable: boolean; speaking: boolean; quality?: VoiceState["quality"][number]; keysChanged: boolean; onMenu: (event: MouseEvent, member: Member) => void }) {
  const status = [member.away && "away", member.serverMuted && "muted by an admin", member.deafened && "deafened", member.muted && !member.deafened && "muted", speaking && "talking", keysChanged && "security keys changed"].filter(Boolean).join(", ");
  return (
    <li>
      <button
        type="button"
        class={`member${speaking ? " is-speaking" : ""}${member.away ? " is-away" : ""}`}
        title={member.away ? `Away${member.awayMessage ? `: ${member.awayMessage}` : ""}` : undefined}
        aria-label={status ? `${member.username}, ${status}` : member.username}
        draggable={draggable}
        onDragStart={(event) => {
          event.dataTransfer?.setData(MEMBER_DRAG, String(member.id));
          if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
        }}
        onClick={(event) => onMenu(event, member)}
        onContextMenu={(event) => onMenu(event, member)}
      >
        <Avatar name={member.username} src={member.avatar} size={24} round />
        <span class="member__name">{member.username}{self && " (you)"}</span>
        {member.away && <span class="member__flag" title={member.awayMessage || "Away"}><Icon name="schedule" size={14} /></span>}
        {member.admin && <span class="member__admin" title="Admin"><Icon name="shield" size={14} /></span>}
        {member.serverMuted && <span class="member__flag is-server"><OffIcon name="mic" size={14} /></span>}
        {!member.serverMuted && member.muted && <span class="member__flag"><OffIcon name="mic" size={14} /></span>}
        {member.deafened && <span class="member__flag"><Icon name="volume_off" size={14} /></span>}
        {keysChanged && <span class="member__flag is-keys" title="Security keys changed. Check their security code in Client info."><Icon name="warning" size={14} /></span>}
        <Signal quality={quality} />
      </button>
    </li>
  );
}

function ChannelPane({ voice, state, channel, onJoin, onFiles, onConfirm }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  onJoin: () => void;
  onFiles: () => void;
  onConfirm: (confirm: Confirm) => void;
}) {
  const text = state.text[channel.id];
  const mine = state.channelId === channel.id;
  const [draft, setDraft] = useState("");
  const [editing, setEditing] = useState<TextMessage | null>(null);
  const [sending, setSending] = useState(false);
  const [pending, setPending] = useState<Pending[]>([]);
  const [picker, setPicker] = useState(false);
  const [opened, setOpened] = useState<{ images: MediaItem[]; index: number } | null>(null);
  const [replying, setReplying] = useState<TextMessage | null>(null);
  /** The reaction picker, and the message and button it belongs to. */
  const [reacting, setReacting] = useState<{ message: TextMessage; anchor: HTMLElement } | null>(null);
  const [editDraft, setEditDraft] = useState("");
  const [flash, setFlash] = useState<number | null>(null);
  /** The last log entry seen with the log open, for the badge on its button. */
  const [seenSeq, setSeenSeq] = useState(0);
  const [dropping, setDropping] = useState(false);
  /** The emoji shortcut being typed, and the highlighted suggestion. */
  const [suggest, setSuggest] = useState<{ prefix: string; index: number } | null>(null);
  /** When this person last typed here, for their own line in the typing notice. */
  const [typedAt, setTypedAt] = useState(0);
  const [, setTick] = useState(0);
  const [showLog, setShowLog] = useState(() => loadVoicePrefs().showLog);
  const nextKey = useRef(1);
  const attachPicker = useRef<HTMLInputElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  /** Whether the list was at the bottom before the last change. */
  const pinned = useRef(true);
  /** Height before earlier messages were added, to hold the reading position. */
  const heightBefore = useRef<number | null>(null);
  const count = text?.messages.length ?? 0;

  useEffect(() => {
    voice.view(channel.id);
    voice.loadText(channel.id).catch((failure) => toastError("Couldn't load the chat", failure));
    const onFocus = () => voice.view(channel.id);
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
      voice.view(null);
    };
  }, []);

  useLayoutEffect(() => {
    const list = scroller.current;
    if (!list) return;
    if (heightBefore.current !== null) {
      list.scrollTop += list.scrollHeight - heightBefore.current;
      heightBefore.current = null;
    } else if (pinned.current) {
      list.scrollTop = list.scrollHeight;
    }
  }, [count, text?.loaded]);

  function loadEarlier() {
    heightBefore.current = scroller.current?.scrollHeight ?? null;
    voice.loadText(channel.id, true).catch((failure) => toastError("Couldn't load earlier messages", failure));
  }

  // The typing notice for yourself fades as it does for others.
  useEffect(() => {
    if (!typedAt) return undefined;
    const timer = window.setTimeout(() => setTick((tick) => tick + 1), 6_050);
    return () => window.clearTimeout(timer);
  }, [typedAt]);
  useEffect(() => () => pending.forEach((item) => { item.cancel.abort(); if (item.preview) URL.revokeObjectURL(item.preview); }), []);

  function attach(files: FileList | File[] | null | undefined) {
    const room = 4 - pending.length;
    const chosen = Array.from(files ?? []);
    if (chosen.length > room) toast("Up to 4 attachments", "A message can carry up to four images, videos or sounds.");
    for (const file of chosen.slice(0, Math.max(0, room))) {
      const item: Pending = {
        key: nextKey.current++,
        file,
        preview: file.type.startsWith("image/") ? URL.createObjectURL(file) : undefined,
        done: 0,
        cancel: new AbortController(),
      };
      setPending((current) => [...current, item]);
      voice.uploadAttachment(channel.id, file, (done) => {
        setPending((current) => current.map((entry) => (entry.key === item.key ? { ...entry, done } : entry)));
      }, item.cancel.signal).then((attachment) => {
        setPending((current) => current.map((entry) => (entry.key === item.key ? { ...entry, attachment, done: 1 } : entry)));
      }, (failure) => {
        if (!item.cancel.signal.aborted) toastError(`Couldn't attach ${file.name}`, failure);
        removePending(item);
      });
    }
  }

  function removePending(item: Pending) {
    item.cancel.abort();
    if (item.preview) URL.revokeObjectURL(item.preview);
    setPending((current) => current.filter((entry) => entry.key !== item.key));
  }

  /** Puts text where the caret is, replacing `replace` characters before it. */
  function insert(text: string, replace = 0) {
    const box = field.current;
    if (!box) return setDraft(draft + text);
    const start = box.selectionStart - replace;
    box.setRangeText(text, Math.max(0, start), box.selectionEnd, "end");
    setDraft(box.value);
    setSuggest(null);
    box.focus();
  }

  const matches = suggest ? emojiMatches(suggest.prefix, state.emojis) : [];
  const uploading = pending.some((item) => !item.attachment);

  async function send() {
    const body = draft.trim();
    const attachments = pending.flatMap((item) => (item.attachment ? [item.attachment] : []));
    if ((!body && attachments.length === 0) || sending || uploading) return;
    setSending(true);
    try {
      await voice.sendText(channel.id, body, attachments, replying?.id ?? null);
      pinned.current = true;
      setDraft("");
      setReplying(null);
      setTypedAt(0);
      pending.forEach((item) => item.preview && URL.revokeObjectURL(item.preview));
      setPending([]);
    } catch (failure) {
      toastError("Couldn't send the message", failure);
    } finally {
      setSending(false);
      field.current?.focus();
    }
  }

  function messageMenu(event: MouseEvent, message: TextMessage) {
    if (message.deleted) return;
    const own = message.author.id === state.me?.id;
    const anchor = event.currentTarget as HTMLElement;
    const read = textOf(message.body, message.plain);
    const readable = read.state === "ok" || read.state === "plain";
    const entries: MenuEntry[] = [
      { icon: "mood", label: "Add reaction", run: () => setReacting({ message, anchor }) },
      { icon: "reply", label: "Reply", run: () => startReply(message) },
      own && readable && { icon: "edit", label: "Edit", run: () => startEdit(message) },
      read.body && { icon: "content_copy", label: "Copy text", run: () => void copyText(read.body) },
    ].filter(Boolean) as MenuEntry[];
    if (own || voice.can("message.moderate")) {
      entries.push("rule", { icon: "delete", label: "Delete", danger: true, run: () => remove(message, false) });
    }
    openMenu(event, entries);
  }

  function startReply(message: TextMessage) {
    setReplying(message);
    setEditing(null);
    field.current?.focus();
  }

  function startEdit(message: TextMessage) {
    const read = textOf(message.body, message.plain);
    // Text that can't be read can't be edited: there is nothing to start from.
    if (read.state !== "ok" && read.state !== "plain") return;
    setEditing(message);
    setEditDraft(read.body);
  }

  async function saveEdit() {
    if (!editing) return;
    const body = editDraft.trim();
    if (body === textOf(editing.body, editing.plain).body) return setEditing(null);
    // Emptied, a message with nothing else in it is deleted instead, as Discord asks.
    if (!body && editing.attachments.length === 0) {
      const message = editing;
      setEditing(null);
      return remove(message, false);
    }
    try {
      await voice.editText(editing, body);
      setEditing(null);
      field.current?.focus();
    } catch (failure) {
      toastError("Couldn't edit the message", failure);
    }
  }

  function remove(message: TextMessage, skipConfirm: boolean) {
    const run = () => voice.deleteText(message.id);
    if (skipConfirm) return act("Couldn't delete the message", run());
    onConfirm({ title: "Delete message", body: "Delete this message for everyone? Hold Shift when you click Delete to skip this next time.", label: "Delete", run });
  }

  function react(message: TextMessage, emoji: string, on: boolean) {
    act("Couldn't react", voice.react(message, emoji, on));
  }

  function toggleReaction(message: TextMessage, emoji: string) {
    const me = state.me?.id;
    const mine = me !== undefined && message.reactions.some((reaction) => reaction.emoji === emoji && reaction.userIds.includes(me));
    react(message, emoji, !mine);
  }

  /** Scrolls to the message a reply answers and lights it up. */
  function jumpTo(id: number) {
    const target = scroller.current?.querySelector(`[data-message="${id}"]`);
    if (!target) return toast("Further back", "That message is further back in the chat. Load earlier messages to see it.");
    target.scrollIntoView({ block: "center", behavior: "smooth" });
    setFlash(id);
    window.setTimeout(() => setFlash((current) => (current === id ? null : current)), 1_600);
  }

  const offline = state.service !== "running";
  const voiced = channel.kind === "voice";
  const shares = mine ? state.shares : [];
  const myQuality = state.me ? state.quality[state.me.id] : undefined;
  const shaky = mine && state.media === "on" && signalLevel(myQuality) === 1;
  const selfTyping = Boolean(draft.trim()) && Date.now() - typedAt < 6_000;
  const lastSeq = state.log.at(-1)?.seq ?? 0;
  // While the log is open everything in it counts as seen.
  useEffect(() => {
    if (showLog) setSeenSeq(lastSeq);
  }, [showLog, lastSeq]);
  const newInLog = showLog ? 0 : unseen(state.log, seenSeq);

  function toggleLog(open: boolean) {
    setShowLog(open);
    saveVoicePrefs({ ...loadVoicePrefs(), showLog: open });
  }

  return (
    <div class="voice__main">
      <div class="voice__channel-head">
        {voiced ? (
          <div class="voice__channel-title">
            <strong><Icon name="volume_up" size={18} />{channel.name}<Sealing history={state.history} /></strong>
            <small>{channel.topic && `${channel.topic} · `}{channel.bitrate / 1000} kbps Opus{channel.screenshare && " · screen sharing up to 1080p"}</small>
          </div>
        ) : (
          <div class="voice__channel-title">
            <strong><Icon name="tag" size={18} />{channel.name}<Sealing history={state.history} /></strong>
            {channel.topic && <small>{channel.topic}</small>}
          </div>
        )}
        <span class="vbadged">
          <IconButton
            icon="history"
            label={showLog ? "Hide the server log" : newInLog ? `Show the server log, ${newInLog} new` : "Show the server log"}
            size="md"
            active={showLog}
            onClick={() => toggleLog(!showLog)}
          />
          {!showLog && newInLog > 0 && <span class="vbadge" aria-hidden="true">{newInLog > 99 ? "99+" : newInLog}</span>}
        </span>
        <IconButton icon="folder" label={`Files in ${channel.name}`} size="md" onClick={onFiles} />
        {!voiced ? null : mine ? (
          <>
            <VoiceStatus state={state} />
            <button type="button" class="button button--sm" onClick={() => act("Couldn't leave the channel", voice.leave())}>Leave</button>
          </>
        ) : (
          <button type="button" class="button button--primary button--sm" disabled={offline} title={offline ? "Voice is offline on this server" : undefined} onClick={onJoin}>
            <Icon name="volume_up" size={16} />Join voice
          </button>
        )}
      </div>

      {shaky && myQuality && (
        <div class="alert alert--danger vshaky" role="alert">
          <Icon name="warning" size={18} />Your connection is unstable. {qualityText(myQuality)}.
        </div>
      )}

      <div class="voice__body">
      <div class="voice__column">
      {shares.length > 0 && (
        <div class="stage" aria-label="Screen shares">
          {shares.map((share) => <ShareTile key={share.userId} share={share} onMute={(muted) => voice.setStreamMuted(share.userId, muted)} />)}
        </div>
      )}

      <div
        class={`chat${dropping ? " is-dropping" : ""}`}
        ref={scroller}
        onDragOver={(event) => {
          if (!event.dataTransfer?.types.includes("Files")) return;
          event.preventDefault();
          setDropping(true);
        }}
        onDragLeave={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDropping(false);
        }}
        onDrop={(event) => {
          if (!event.dataTransfer?.files.length) return;
          event.preventDefault();
          setDropping(false);
          attach(event.dataTransfer.files);
        }}
        role="log"
        aria-label={`${channel.name} text chat`}
        onScroll={(event) => {
          const list = event.currentTarget;
          pinned.current = list.scrollHeight - list.scrollTop - list.clientHeight < 48;
        }}
      >
        {text?.hasMore && (
          <button type="button" class="button button--ghost button--sm chat__earlier" disabled={text.loading} onClick={loadEarlier}>
            {text.loading ? "Loading…" : "Load earlier messages"}
          </button>
        )}
        {!text?.loaded && <Spinner label="Loading chat" />}
        {text?.loaded && count === 0 && <EmptyState icon="chat_bubble" title="No messages yet" sub={`Text in ${channel.name} stays here for everyone on the server.`} />}
        {text?.messages.map((message, index) => {
          const previous = text.messages[index - 1];
          const newDay = !previous || !sameDay(iso(previous.createdAt), iso(message.createdAt));
          const grouped = !newDay && !message.replyTo && previous.author.id === message.author.id && message.createdAt - previous.createdAt < 5 * 60_000;
          const own = message.author.id === state.me?.id;
          const mayDelete = own || voice.can("message.moderate");
          const isEditing = editing?.id === message.id;
          const shown = shownAttachments(message);
          const images = shown.filter((item) => item.kind === "image");
          const media = shown.filter((item) => item.kind !== "image");
          const read = textOf(message.body, message.plain);
          // A reply to you stands out, as a mention does in Discord.
          const forMe = !own && message.replyTo?.author.id === state.me?.id && !message.replyTo?.deleted;
          const classes = ["line", grouped && "line--grouped", forMe && "is-for-me", flash === message.id && "is-flash", isEditing && "is-editing", reacting?.message.id === message.id && "is-active"].filter(Boolean).join(" ");
          return (
            <div key={message.id}>
              {newDay && <p class="chat__day overline">{dayLabel(iso(message.createdAt))}</p>}
              <div class={classes} data-message={message.id} onContextMenu={(event) => messageMenu(event, message)}>
                {message.replyTo && <ReplyPreview reply={message.replyTo} me={state.me?.id} onJump={jumpTo} />}
                <div class="line__row">
                  {grouped
                    ? <span class="line__gutter"><small>{clockTime(iso(message.createdAt))}</small></span>
                    : <Avatar name={message.author.username} src={message.author.avatar} size={32} round />}
                  <div class="line__body">
                    {!grouped && <p class="line__meta"><strong style={{ color: nameColor(message.author.id, state.me?.id) }}>{message.author.username}</strong><small title={new Date(message.createdAt).toLocaleString()}>{clockTime(iso(message.createdAt))}</small></p>}
                    {message.deleted && <p class="line__text line__text--gone">Message deleted</p>}
                    {!message.deleted && isEditing && (
                      <div class="line__edit">
                        <textarea
                          class="input"
                          aria-label="Edit message"
                          rows={1}
                          maxLength={state.messageLimit}
                          value={editDraft}
                          ref={(box) => {
                            if (box && document.activeElement !== box && !box.dataset.focused) {
                              box.dataset.focused = "1";
                              box.focus();
                              box.setSelectionRange(box.value.length, box.value.length);
                            }
                          }}
                          onInput={(event) => setEditDraft(event.currentTarget.value)}
                          onKeyDown={(event) => {
                            if (event.key === "Escape") {
                              event.stopPropagation();
                              setEditing(null);
                              field.current?.focus();
                            } else if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
                              event.preventDefault();
                              void saveEdit();
                            }
                          }}
                        />
                        <small>
                          Escape to <button type="button" class="link" onClick={() => setEditing(null)}>cancel</button>
                          {" · "}Enter to <button type="button" class="link" onClick={() => void saveEdit()}>save</button>
                        </small>
                      </div>
                    )}
                    {!message.deleted && !isEditing && (read.state === "waiting" || read.state === "failed") && (
                      <p class="line__text line__text--sealed">{read.state === "waiting" ? WAITING_TEXT : FAILED_TEXT}</p>
                    )}
                    {!message.deleted && !isEditing && read.body && (
                      <p class="line__text">
                        <RichText body={read.body} emojis={state.emojis} voice={voice} />
                        {message.editedAt && <small class="line__edited" title={`Edited ${new Date(message.editedAt).toLocaleString()}`}> (edited)</small>}
                      </p>
                    )}
                    {!message.deleted && read.state === "plain" && (
                      <small class="line__flag" title="Sent before this server encrypted messages">Not encrypted</small>
                    )}
                    {!message.deleted && read.state === "ok" && !read.verified && (
                      <small class="line__flag is-warning" title="The message decrypted, but its signature didn't match a known device of its author"><Icon name="warning" size={14} />Sender couldn't be verified</small>
                    )}
                    {!message.deleted && images.length > 0 && <Gallery images={images} voice={voice} onOpen={(index) => setOpened({ images, index })} />}
                    {!message.deleted && media.length > 0 && (
                      <div class="line__attachments">
                        {media.map((attachment) => <AttachmentView key={attachment.id} attachment={attachment} voice={voice} />)}
                      </div>
                    )}
                    {!message.deleted && (
                      <Reactions
                        reactions={message.reactions}
                        state={state}
                        voice={voice}
                        onReact={(emoji, on) => react(message, emoji, on)}
                        onAdd={(anchor) => setReacting({ message, anchor })}
                      />
                    )}
                  </div>
                </div>
                {!message.deleted && !isEditing && (
                  <MessageTools
                    message={message}
                    own={own}
                    mayDelete={mayDelete}
                    state={state}
                    onReact={(emoji) => toggleReaction(message, emoji)}
                    onPicker={(anchor) => setReacting({ message, anchor })}
                    onReply={() => startReply(message)}
                    onEdit={() => startEdit(message)}
                    onDelete={(skip) => remove(message, skip)}
                    onMore={(event) => messageMenu(event, message)}
                  />
                )}
              </div>
            </div>
          );
        })}
      </div>

      <TypingLine state={state} channelId={channel.id} selfTyping={selfTyping} />
      <div class="chat__composer">
        <PendingTray pending={pending} onRemove={removePending} />
        {matches.length > 0 && (
          <ul class="vsuggest" role="listbox" aria-label="Emoji suggestions">
            {matches.map((match, index) => (
              <li key={match.name} role="option" aria-selected={index === suggest!.index}>
                <button type="button" onMouseDown={(event) => { event.preventDefault(); insert(match.custom ? `:${match.name}: ` : `${match.glyph} `, suggest!.prefix.length + 1); }}>
                  {match.custom ? <img class="emoji" src={voice.mediaUrl("emojis", match.custom.id)} alt="" /> : <span>{match.glyph}</span>}
                  :{match.name}:
                </button>
              </li>
            ))}
          </ul>
        )}
        {picker && <EmojiPicker emojis={state.emojis} voice={voice} onPick={(text) => { insert(text); setPicker(false); }} />}
        {replying && (
          <div class="chat__replying" role="status">
            <span>Replying to <strong style={{ color: nameColor(replying.author.id, state.me?.id) }}>{replying.author.id === state.me?.id ? "yourself" : replying.author.username}</strong></span>
            <IconButton icon="close" label="Cancel reply" onClick={() => setReplying(null)} />
          </div>
        )}
        <div class={`chat__box${replying ? " is-replying" : ""}`}>
          {(
            <>
              <IconButton icon="attach_file" label="Attach an image, video or sound" size="md" onClick={() => attachPicker.current?.click()} />
              <input
                ref={attachPicker}
                type="file"
                multiple
                hidden
                accept="image/png,image/jpeg,image/gif,image/webp,video/mp4,video/webm,audio/mpeg,audio/ogg,audio/wav,audio/webm,audio/mp4"
                aria-label="Choose images, videos or sounds"
                onChange={(event) => { attach(event.currentTarget.files); event.currentTarget.value = ""; }}
              />
            </>
          )}
          <textarea
            ref={field}
            rows={1}
            placeholder={`Message ${voiced ? "" : "#"}${channel.name}`}
            aria-label={`Message ${voiced ? "" : "#"}${channel.name}`}
            maxLength={state.messageLimit}
            value={draft}
            onInput={(event) => {
              const box = event.currentTarget;
              setDraft(box.value);
              if (box.value.trim()) {
                setTypedAt(Date.now());
                voice.typing(channel.id);
              }
              const typed = /(?:^|\s):([a-z0-9_]{2,32})$/i.exec(box.value.slice(0, box.selectionStart));
              setSuggest(typed ? { prefix: typed[1].toLowerCase(), index: 0 } : null);
            }}
            onPaste={(event) => {
              const files = Array.from(event.clipboardData?.files ?? []);
              if (files.length) {
                event.preventDefault();
                attach(files);
              }
            }}
            onBlur={() => setSuggest(null)}
            onContextMenu={(event) => openMenu(event, editEntries(event.currentTarget))}
            onKeyDown={(event) => {
              if (matches.length && suggest && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
                event.preventDefault();
                const step = event.key === "ArrowDown" ? 1 : -1;
                setSuggest({ ...suggest, index: (suggest.index + step + matches.length) % matches.length });
              } else if (matches.length && suggest && (event.key === "Enter" || event.key === "Tab")) {
                event.preventDefault();
                const match = matches[suggest.index];
                insert(match.custom ? `:${match.name}: ` : `${match.glyph} `, suggest.prefix.length + 1);
              } else if (event.key === "Escape" && suggest) {
                setSuggest(null);
              } else if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
                event.preventDefault();
                void send();
              } else if (event.key === "Escape" && replying) {
                setReplying(null);
              } else if (event.key === "ArrowUp" && !draft) {
                // As in Discord: up in an empty box edits your last message.
                const last = [...(text?.messages ?? [])].reverse().find((item) => {
                  const read = textOf(item.body, item.plain).state;
                  return item.author.id === state.me?.id && !item.deleted && (read === "ok" || read === "plain");
                });
                if (last) {
                  event.preventDefault();
                  startEdit(last);
                }
              }
            }}
          />
          <IconButton icon="mood" label="Emoji" size="md" active={picker} onClick={() => setPicker(!picker)} />
          <IconButton icon="send" label={uploading ? "Waiting for attachments" : "Send message"} size="md" onClick={() => void send()} />
        </div>
      </div>
      </div>
      {showLog && <ServerLogPanel state={state} voice={voice} onClose={() => toggleLog(false)} />}
      </div>
      {opened && <Lightbox images={opened.images} start={opened.index} voice={voice} onClose={() => setOpened(null)} />}
      {reacting && (
        <ReactionPicker
          anchor={reacting.anchor}
          state={state}
          voice={voice}
          onPick={(emoji) => {
            toggleReaction(reacting.message, emoji);
            setReacting(null);
          }}
          onClose={() => setReacting(null)}
        />
      )}
    </div>
  );
}

function VoiceStatus({ state }: { state: VoiceState }) {
  // Connected but without its key yet, nothing is sent: the voice is being secured.
  const securing = state.media === "on" && !state.voiceSecured;
  const label = securing ? "Securing voice…" : { off: "Not connected", connecting: "Connecting voice", on: "Voice connected", reconnecting: "Reconnecting voice", failed: "Voice failed" }[state.media];
  return (
    <span class={`voice-status voice-status--${securing ? "connecting" : state.media}`} role="status" title={state.mediaError || undefined}>
      {label}
    </span>
  );
}

/** The lock beside a channel's name, and the history notice when the operator can read text history. */
function Sealing({ history }: { history: boolean }) {
  return (
    <>
      <span class="vseal" role="img" aria-label="End-to-end encrypted" title="End-to-end encrypted"><Icon name="lock" size={15} /></span>
      {history && (
        <span class="vseal vseal--history" role="img" aria-label="History on this server can be read by its operator" title="History on this server can be read by its operator. Its operator lets newcomers read text history straight away, so the server holds a key to it.">
          <Icon name="visibility" size={15} />
        </span>
      )}
    </>
  );
}

function ShareTile({ share, onMute }: { share: ScreenShare; onMute: (muted: boolean) => void }) {
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => (video.current ? share.attach(video.current) : undefined), [share.attach]);
  return (
    <figure class="stage__tile">
      <video ref={video} autoplay playsInline muted />
      <figcaption>
        <Icon name="cast" size={16} />{share.username}'s screen
        <button
          type="button"
          class={`icon-button${share.muted ? " is-off" : ""}`}
          aria-pressed={share.muted}
          aria-label={share.muted ? `Unmute ${share.username}'s stream` : `Mute ${share.username}'s stream`}
          title={share.muted ? "Unmute this stream's sound" : "Mute this stream's sound, for you only"}
          onClick={() => onMute(!share.muted)}
        >
          <Icon name={share.muted ? "volume_off" : "volume_up"} />
        </button>
        <IconButton icon="fullscreen" label={`Watch ${share.username}'s screen full screen`} onClick={() => void video.current?.requestFullscreen().catch(() => undefined)} />
      </figcaption>
    </figure>
  );
}

function TextDialog({ ask, onClose }: { ask: Extract<Ask, { kind: "text" }>; onClose: () => void }) {
  const [value, setValue] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  async function run() {
    const clean = value.trim();
    if (!clean && !ask.optional) return;
    setBusy(true);
    setError("");
    try {
      await ask.run(clean);
      onClose();
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy(false);
    }
  }
  return (
    <Dialog
      title={ask.title}
      onClose={onClose}
      footer={(
        <>
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="submit" form="voice-ask" class="button button--primary" disabled={busy}>{ask.action}</button>
        </>
      )}
    >
      <form id="voice-ask" class="voice-form" onSubmit={(event) => { event.preventDefault(); void run(); }}>
        <div class="field">
          <label for="voice-ask-value">{ask.label}</label>
          <input id="voice-ask-value" class="input input--lg" autoFocus autoComplete="off" maxLength={ask.maxLength} required={!ask.optional} value={value} onInput={(event) => setValue(event.currentTarget.value)} />
        </div>
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </form>
    </Dialog>
  );
}

/** Edits `channel`, or creates a channel starting as `kind`. A channel's kind is chosen once, here. */
function ChannelDialog({ voice, channel, kind: initialKind = "voice", onClose, onCreated }: {
  voice: VoiceClient;
  channel?: Channel;
  kind?: ChannelKind;
  onClose: () => void;
  onCreated?: (channel: Channel) => void;
}) {
  const [form, setForm] = useState({
    name: channel?.name ?? "",
    kind: channel?.kind ?? initialKind,
    topic: channel?.topic ?? "",
    kbps: (channel?.bitrate ?? 64_000) / 1000,
    screenshare: channel?.screenshare ?? true,
  });
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const voiced = form.kind === "voice";
  async function save() {
    setBusy(true);
    setError("");
    // Bitrate and screen sharing mean nothing without voice, so a text channel leaves them alone.
    const audio = voiced ? { bitrate: form.kbps * 1000, screenshare: form.screenshare } : {};
    try {
      if (channel) {
        await voice.updateChannel(channel.id, { name: form.name, topic: form.topic, ...audio });
      } else {
        const created = await voice.createChannel({ name: form.name, kind: form.kind, topic: form.topic, ...audio });
        onCreated?.(created.channel);
      }
      onClose();
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy(false);
    }
  }
  const kinds: { id: ChannelKind; icon: string; label: string; hint: string }[] = [
    { id: "text", icon: "tag", label: "Text", hint: "Messages, images, files and reactions" },
    { id: "voice", icon: "volume_up", label: "Voice", hint: "Talk and share screens, with a chat beside it" },
  ];
  return (
    <Dialog
      title={channel ? `Edit ${voiced ? "voice" : "text"} channel` : "Create channel"}
      onClose={onClose}
      footer={(
        <>
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="submit" form="voice-channel" class="button button--primary" disabled={busy}>{channel ? "Save" : "Create"}</button>
        </>
      )}
    >
      <form id="voice-channel" class="voice-form" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        {!channel && (
          <fieldset class="vsettings__group">
            <legend>Channel type</legend>
            <div class="vmodes" role="radiogroup" aria-label="Channel type">
              {kinds.map((option) => (
                <label class={`vmode vkind${form.kind === option.id ? " is-active" : ""}`} key={option.id}>
                  <input type="radio" name="voice-channel-kind" checked={form.kind === option.id} onChange={() => setForm({ ...form, kind: option.id })} />
                  <Icon name={option.icon} size={20} />
                  <span><strong>{option.label}</strong><small>{option.hint}</small></span>
                </label>
              ))}
            </div>
          </fieldset>
        )}
        <div class="field">
          <label for="voice-channel-name">Channel name</label>
          <input id="voice-channel-name" class="input input--lg" autoFocus={!channel} required maxLength={40} value={form.name} onInput={(event) => setForm({ ...form, name: event.currentTarget.value })} />
        </div>
        <div class="field">
          <label for="voice-channel-topic">Topic</label>
          <input id="voice-channel-topic" class="input input--lg" maxLength={200} value={form.topic} onInput={(event) => setForm({ ...form, topic: event.currentTarget.value })} />
        </div>
        {voiced && (
          <>
            <div class="field">
              <label for="voice-channel-quality">Voice quality: {form.kbps} kbps</label>
              <input id="voice-channel-quality" type="range" min={16} max={128} step={8} value={form.kbps} onInput={(event) => setForm({ ...form, kbps: Number(event.currentTarget.value) })} />
              <small>Opus. 64 kbps suits speech; higher uses more bandwidth for everyone in the channel. Applies straight away to the people inside.</small>
            </div>
            <label class="switch">
              <input type="checkbox" role="switch" checked={form.screenshare} onChange={(event) => setForm({ ...form, screenshare: event.currentTarget.checked })} />
              <span class="switch__track" />
              <span class="switch__text"><span>Screen sharing</span><small>Up to 1080p at 30 frames a second</small></span>
            </label>
          </>
        )}
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </form>
    </Dialog>
  );
}

/** Microphone and speaker choices. Device names appear once the microphone has been allowed. */

function bytes(count: number): string {
  if (count < 1024) return `${Math.round(count)} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = count / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value >= 100 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

function duration(milliseconds: number): string {
  const total = Math.max(0, Math.floor(milliseconds / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  if (hours) return `${hours}h ${String(minutes).padStart(2, "0")}m ${String(seconds).padStart(2, "0")}s`;
  return minutes ? `${minutes}m ${String(seconds).padStart(2, "0")}s` : `${seconds}s`;
}

const percent = (value: number) => `${value < 10 ? value.toFixed(1) : Math.round(value)}%`;

/** How often client info is asked for again while it is open. */
const INFO_EVERY_MS = 1_000;

/**
 * A connected person's details, kept current while open. The connection
 * figures come from their own app, a couple of seconds behind.
 */
function ClientInfoDialog({ voice, state, member, onConfirm, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  member: Member;
  onConfirm: (confirm: Confirm) => void;
  onClose: () => void;
}) {
  const [info, setInfo] = useState<MemberInfo | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let current = true;
    const load = () => voice.memberInfo(member.id).then(
      (loaded) => { if (current) { setInfo(loaded); setError(""); } },
      (failure) => { if (current) setError(errorMessage(failure)); },
    );
    void load();
    const timer = window.setInterval(() => void load(), INFO_EVERY_MS);
    return () => {
      current = false;
      window.clearInterval(timer);
    };
  }, [member.id]);

  const channel = state.channels.find((item) => item.id === info?.channelId);
  const stats = info?.stats;
  const none = "Not in a channel";
  const rows: [string, string][] = info ? [
    ["Username", info.username],
    ["Role", info.admin ? "Admin" : "Member"],
    ["Channel", channel?.name ?? "None"],
    ["Connected for", duration(info.connectedMs)],
    ["Idle for", duration(info.idleMs)],
    ["Ping", info.ping === null ? "Measuring…" : `${info.ping} ms`],
    ["Packet loss", stats ? `${percent(stats.lossSent)} sent · ${percent(stats.lossReceived)} received` : none],
    ["Bytes sent", stats ? bytes(stats.bytesSent) : none],
    ["Bytes received", stats ? bytes(stats.bytesReceived) : none],
    ["Bandwidth, last second", stats ? `${bytes(stats.rateSent)}/s sent · ${bytes(stats.rateReceived)}/s received` : none],
    ["Voice codec", stats ? (stats.voiceBitrate ? `Opus, up to ${Math.round(stats.voiceBitrate / 1000)} kbps` : "Opus, microphone closed") : none],
  ] : [];

  return (
    <Dialog title={`Client info: ${member.username}`} onClose={onClose} footer={<button type="button" class="button button--primary" onClick={onClose}>Close</button>}>
      {error && <div class="alert alert--danger" role="alert">{error}</div>}
      {!info && !error && <Spinner label="Loading client info" />}
      {info && (
        <dl class="vinfo">
          {rows.map(([label, value]) => (
            <div key={label}><dt>{label}</dt><dd>{value}</dd></div>
          ))}
        </dl>
      )}
      <SecurityCode voice={voice} state={state} member={member} />
      {member.id === state.me?.id && <OwnDevices voice={voice} state={state} onConfirm={onConfirm} />}
    </Dialog>
  );
}

const deviceDate = (at: number) => new Date(at).toLocaleString(undefined, { day: "numeric", month: "short", year: "numeric", hour: "numeric", minute: "2-digit" });

/**
 * This person's devices on the server, each a holder of their keys. One
 * no longer used can be removed so it gets no later keys; the server also
 * removes devices unseen for 90 days.
 */
function OwnDevices({ voice, state, onConfirm }: { voice: VoiceClient; state: VoiceState; onConfirm: (confirm: Confirm) => void }) {
  const devices = state.myDevices;
  return (
    <section class="vcode" aria-label="Your devices on this server">
      <h3 class="vcode__title"><Icon name="devices" size={16} />Your devices on this server</h3>
      {devices.length === 0 ? <p class="muted">None registered yet.</p> : (
        <dl class="vinfo vdevices">
          {devices.map((device) => (
            <div key={device.deviceId} data-device={device.deviceId}>
              <dt>Added {deviceDate(device.createdAt)}</dt>
              <dd>
                {device.current ? <span class="vdevices__here">This computer</span> : (
                  <button
                    type="button"
                    class="button button--ghost button--sm"
                    onClick={() => onConfirm({
                      title: "Remove device",
                      body: `Remove the device added ${deviceDate(device.createdAt)}? It won't get keys for new messages or voice on this server. If it connects again it is added back as a new device.`,
                      label: "Remove",
                      run: () => voice.removeDevice(device.deviceId),
                    })}
                  >Remove</button>
                )}
              </dd>
            </div>
          ))}
        </dl>
      )}
      <small class="vcode__hint">Devices unseen for 90 days are removed by the server.</small>
    </section>
  );
}

/**
 * A person's security code: a digest of their devices' public keys, which two
 * people compare to know nobody slipped a device in between them.
 */
function SecurityCode({ voice, state, member }: { voice: VoiceClient; state: VoiceState; member: Member }) {
  const self = member.id === state.me?.id;
  const [code, setCode] = useState<string | null | undefined>(undefined);
  const changed = state.keysChanged.includes(member.id);
  useEffect(() => {
    let current = true;
    voice.securityCode(member.id).then((made) => { if (current) setCode(made); }, () => { if (current) setCode(null); });
    return () => { current = false; };
  }, [member.id, state.keysChanged.length]);
  // Looking here is how the change is checked.
  useEffect(() => () => voice.acknowledgeKeys(member.id), [member.id]);
  const groups = code ? code.split(" ") : [];
  return (
    <section class="vcode" aria-label={self ? "Your security code" : `${member.username}'s security code`}>
      <h3 class="vcode__title"><Icon name="lock" size={16} />{self ? "Your security code" : "Security code"}</h3>
      {changed && (
        <div class="alert vcode__changed" role="alert"><Icon name="warning" size={16} />{member.username}'s security keys changed since you last saw them.</div>
      )}
      {code === undefined && <Spinner label="Working out the security code" />}
      {code === null && <p class="muted">No security keys yet: {self ? "this device hasn't registered" : `${member.username} hasn't connected with encryption`}.</p>}
      {code && (
        <p class="vcode__digits" aria-label={code}>
          {groups.map((group, index) => <span key={index}>{group}</span>)}
        </p>
      )}
      <small class="vcode__hint">
        {self
          ? "Others see this code for you in your Client info. If theirs matches, your conversations are end-to-end encrypted."
          : `Compare this with what ${member.username} sees as their own code in their Client info. If it matches, your conversation is end-to-end encrypted.`}
      </small>
    </section>
  );
}

interface Upload {
  key: number;
  name: string;
  done: number;
  cancel: AbortController;
}

/** A channel's files: upload, download and delete. Files can also be dropped onto it. */
function FilesDialog({ voice, state, channelId, onConfirm, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  channelId: string;
  onConfirm: (confirm: Confirm) => void;
  onClose: () => void;
}) {
  const channel = state.channels.find((item) => item.id === channelId);
  const [files, setFiles] = useState<ChannelFile[] | null>(null);
  const [error, setError] = useState("");
  const [uploads, setUploads] = useState<Upload[]>([]);
  const [over, setOver] = useState(false);
  const picker = useRef<HTMLInputElement>(null);
  const nextKey = useRef(1);
  const changed = state.filesChanged[channelId] ?? 0;
  const limit = state.fileLimit;

  useEffect(() => {
    let current = true;
    voice.listFiles(channelId).then(
      (loaded) => { if (current) { setFiles(loaded); setError(""); } },
      (failure) => { if (current) setError(errorMessage(failure)); },
    );
    return () => { current = false; };
  }, [channelId, changed, state.keysTick]);
  // The channel was deleted while its files were open.
  useEffect(() => {
    if (!channel) onClose();
  }, [channel]);
  useEffect(() => () => uploads.forEach((upload) => upload.cancel.abort()), []);

  function send(list: FileList | File[] | null | undefined) {
    for (const file of Array.from(list ?? [])) {
      const upload: Upload = { key: nextKey.current++, name: file.name, done: 0, cancel: new AbortController() };
      setUploads((current) => [...current, upload]);
      voice.uploadFile(channelId, file, (done) => {
        setUploads((current) => current.map((item) => (item.key === upload.key ? { ...item, done } : item)));
      }, upload.cancel.signal).catch((failure) => {
        if (!upload.cancel.signal.aborted) toastError(`Couldn't upload ${file.name}`, failure);
      }).finally(() => setUploads((current) => current.filter((item) => item.key !== upload.key)));
    }
  }

  const mayDelete = (file: ChannelFile) => file.uploader.id === state.me?.id || voice.can("file.manage");

  return (
    <Dialog
      title={`Files in ${channel?.name ?? "channel"}`}
      onClose={onClose}
      footer={(
        <>
          <small class="vfiles__limit">{limit.enabled ? `Up to ${Math.floor(limit.maxBytes / 1048576)} MB a file. Everyone on the server can download them.` : "File transfer is switched off on this server."}</small>
          <button type="button" class="button button--ghost" onClick={onClose}>Close</button>
          <button type="button" class="button button--primary" disabled={!limit.enabled} onClick={() => picker.current?.click()}><Icon name="upload" size={18} />Upload</button>
        </>
      )}
    >
      <div
        class={`vfiles${over ? " is-over" : ""}`}
        onDragOver={(event) => {
          if (!limit.enabled || !event.dataTransfer?.types.includes("Files")) return;
          event.preventDefault();
          setOver(true);
        }}
        onDragLeave={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setOver(false);
        }}
        onDrop={(event) => {
          if (!limit.enabled || !event.dataTransfer?.files.length) return;
          event.preventDefault();
          setOver(false);
          send(event.dataTransfer.files);
        }}
      >
        <input ref={picker} type="file" multiple hidden aria-label="Choose files to upload" onChange={(event) => { send(event.currentTarget.files); event.currentTarget.value = ""; }} />
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
        {!files && !error && <Spinner label="Loading files" />}
        {uploads.map((upload) => (
          <div class="vfile vfile--upload" key={upload.key}>
            <Icon name="upload_file" />
            <span class="vfile__text">
              <strong>{upload.name}</strong>
              <progress max={1} value={upload.done} aria-label={`Uploading ${upload.name}`} />
            </span>
            <small>{Math.round(upload.done * 100)}%</small>
            <IconButton icon="close" label={`Cancel uploading ${upload.name}`} onClick={() => upload.cancel.abort()} />
          </div>
        ))}
        {files?.length === 0 && uploads.length === 0 && (
          <EmptyState icon="folder_open" title="No files here yet" sub={limit.enabled ? "Upload a file, or drop one here, to share it with the server." : "File transfer is switched off on this server."} />
        )}
        {files && files.length > 0 && (
          <ul class="vfiles__list" aria-label="Files">
            {files.map((file) => {
              const opened = file.opened;
              const readable = opened?.status === "ok" || opened?.status === "plain";
              const name = opened?.status === "ok" ? opened.name : opened?.status === "plain" ? file.name
                : opened?.status === "waiting" ? WAITING_TEXT : "This file can't be decrypted";
              const size = file.meta ? Math.max(0, file.size - 16) : file.size;
              return (
                <li class={`vfile${readable ? "" : " is-sealed"}`} key={file.id}>
                  <Icon name={readable ? "description" : "lock"} />
                  <span class="vfile__text">
                    <strong title={name}>{name}</strong>
                    <small>
                      {bytes(size)} · {file.uploader.username} · {dayLabel(iso(file.createdAt))} {clockTime(iso(file.createdAt))}
                      {opened?.status === "plain" && <span class="line__flag">Not encrypted</span>}
                      {opened?.status === "ok" && !opened.verified && <span class="line__flag is-warning"><Icon name="warning" size={14} />Uploader couldn't be verified</span>}
                    </small>
                  </span>
                  {readable && (
                    <IconButton icon="download" label={`Download ${name}`} size="md" onClick={() => act(`Couldn't download ${name}`, voice.saveFile(file))} />
                  )}
                  {mayDelete(file) && (
                    <IconButton
                      icon="delete"
                      label={`Delete ${readable ? name : "this file"}`}
                      size="md"
                      onClick={() => onConfirm({ title: "Delete file", body: `Delete ${readable ? name : "this file"} for everyone on the server?`, label: "Delete", run: () => voice.deleteFile(file.id) })}
                    />
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </Dialog>
  );
}

/** How loud one person is for this person, and nobody else. */
function VolumeDialog({ member, onClose }: { member: Member; onClose: () => void }) {
  const [volume, setVolume] = useState(() => loadVoicePrefs().userVolume[String(member.id)] ?? 1);
  const change = (value: number) => {
    setVolume(value);
    const prefs = loadVoicePrefs();
    saveVoicePrefs({ ...prefs, userVolume: { ...prefs.userVolume, [String(member.id)]: value } });
  };
  return (
    <Dialog title={`Volume: ${member.username}`} onClose={onClose} footer={<button type="button" class="button button--primary" onClick={onClose}>Done</button>}>
      <div class="voice-form">
        <div class="field">
          <label for="voice-user-volume">{member.username}'s volume: {Math.round(volume * 100)}%</label>
          <input id="voice-user-volume" type="range" min={0} max={1} step={0.05} value={volume} onInput={(event) => change(Number(event.currentTarget.value))} />
          <small class="voice-form__hint">Only changes how loud they are for you.</small>
        </div>
      </div>
    </Dialog>
  );
}
