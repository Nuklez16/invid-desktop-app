import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { openSite, profilePath } from "../../app/native";
import { ConfirmDialog, type Confirm } from "../../components/confirm";
import { copyText, editEntries, openMenu, type MenuEntry } from "../../components/contextMenu";
import { clockTime, dayLabel, sameDay } from "../../components/time";
import { toast, toastError } from "../../components/toast";
import { Avatar, Dialog, EmptyState, errorMessage, Icon, IconButton, Spinner, useDismiss } from "../../components/ui";
import { addressOf, loadBookmarks, loadVoicePrefs, removeBookmark, saveVoicePrefs, type Bookmark, type VoicePrefs } from "../../services/voice/bookmarks";
import { serverLabel, useVoice, type VoiceClient, type VoiceState } from "../../services/voice/client";
import type { ScreenShare } from "../../services/voice/media";
import type { Channel, ChannelFile, Member, MemberInfo, TextMessage } from "../../services/voice/types";
import { ConnectDialog } from "./Connections";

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
  | { kind: "settings" }
  | { kind: "info"; member: Member }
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
  join(channel: Channel): void;
  createChannel(): void;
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
  const join = (channel: Channel) => act("Couldn't join the channel", voice.join(channel.id));
  const createChannel = () => setAsk({ kind: "text", title: "Create channel", label: "Channel name", action: "Create", maxLength: 40, run: (name) => voice.createChannel(name) });

  function channelMenu(event: MouseEvent, channel: Channel) {
    const index = state.channels.indexOf(channel);
    const reorder = (by: number) => {
      const ids = state.channels.map((item) => item.id);
      [ids[index], ids[index + by]] = [ids[index + by], ids[index]];
      act("Couldn't move the channel", voice.reorderChannels(ids));
    };
    openMenu(event, [
      state.channelId === channel.id
        ? { icon: "logout", label: "Leave channel", run: () => act("Couldn't leave the channel", voice.leave()) }
        : { icon: "volume_up", label: "Join channel", disabled: state.service !== "running", run: () => join(channel) },
      { icon: "folder", label: "Files", run: () => setAsk({ kind: "files", channelId: channel.id }) },
      "rule",
      manage && { icon: "edit", label: "Edit channel", run: () => setAsk({ kind: "channel", channel }) },
      manage && index > 0 && { icon: "arrow_upward", label: "Move up", run: () => reorder(-1) },
      manage && index < state.channels.length - 1 && { icon: "arrow_downward", label: "Move down", run: () => reorder(1) },
      manage && !channel.isDefault && { icon: "star", label: "Make default channel", run: () => act("Couldn't change the default channel", voice.updateChannel(channel.id, { isDefault: true })) },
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
    manage && { icon: "add", label: "Create channel", run: createChannel },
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
          <div class="vchannels__head">
            <span class="overline">Channels</span>
            {voice.can("channel.manage") && <IconButton icon="add" label="Create channel" iconSize={18} onClick={ui.createChannel} />}
          </div>
          {state.channels.map((channel) => {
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
                      <MemberRow key={member.id} member={member} self={member.id === state.me?.id} draggable={mayMove || member.id === state.me?.id} speaking={mine && state.speaking.includes(member.id)} onMenu={ui.memberMenu} />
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
                {outside.map((member) => <MemberRow key={member.id} member={member} self={member.id === state.me?.id} draggable={mayMove || member.id === state.me?.id} speaking={false} onMenu={ui.memberMenu} />)}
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
      {ui.ask?.kind === "settings" && <VoiceSettings voice={voice} onClose={() => ui.setAsk(null)} />}
      {ui.ask?.kind === "info" && <ClientInfoDialog voice={voice} state={state} member={ui.ask.member} onClose={() => ui.setAsk(null)} />}
      {ui.ask?.kind === "files" && <FilesDialog voice={voice} state={state} channelId={ui.ask.channelId} onConfirm={ui.setConfirm} onClose={() => ui.setAsk(null)} />}
      {ui.confirm && <ConfirmDialog confirm={ui.confirm} onClose={() => ui.setConfirm(null)} />}
      {ui.connecting && (
        <ConnectDialog voice={voice} bookmark={ui.connecting.bookmark} onClose={ui.closeConnect} onConnected={ui.closeConnect} />
      )}
    </>
  );
}

function MemberRow({ member, self, draggable, speaking, onMenu }: { member: Member; self: boolean; draggable: boolean; speaking: boolean; onMenu: (event: MouseEvent, member: Member) => void }) {
  const status = [member.serverMuted && "muted by an admin", member.deafened && "deafened", member.muted && !member.deafened && "muted", speaking && "talking"].filter(Boolean).join(", ");
  return (
    <li>
      <button
        type="button"
        class={`member${speaking ? " is-speaking" : ""}`}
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
        {member.admin && <span class="member__admin" title="Admin"><Icon name="shield" size={14} /></span>}
        {member.serverMuted && <span class="member__flag is-server"><OffIcon name="mic" size={14} /></span>}
        {!member.serverMuted && member.muted && <span class="member__flag"><OffIcon name="mic" size={14} /></span>}
        {member.deafened && <span class="member__flag"><Icon name="volume_off" size={14} /></span>}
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

  async function send() {
    const body = draft.trim();
    if (!body || sending) return;
    setSending(true);
    try {
      if (editing) await voice.editText(editing.id, body);
      else await voice.sendText(channel.id, body);
      pinned.current = true;
      setDraft("");
      setEditing(null);
    } catch (failure) {
      toastError(editing ? "Couldn't save the edit" : "Couldn't send the message", failure);
    } finally {
      setSending(false);
      field.current?.focus();
    }
  }

  function messageMenu(event: MouseEvent, message: TextMessage) {
    if (message.deleted) return;
    const own = message.author.id === state.me?.id;
    const entries: MenuEntry[] = [
      { icon: "content_copy", label: "Copy text", run: () => void copyText(message.body) },
    ];
    if (own) {
      entries.push({
        icon: "edit",
        label: "Edit",
        run: () => {
          setEditing(message);
          setDraft(message.body);
          field.current?.focus();
        },
      });
    }
    if (own || voice.can("message.moderate")) {
      entries.push("rule", {
        icon: "delete",
        label: "Delete",
        danger: true,
        run: () => onConfirm({ title: "Delete message", body: "Delete this message for everyone?", label: "Delete", run: () => voice.deleteText(message.id) }),
      });
    }
    openMenu(event, entries);
  }

  const offline = state.service !== "running";
  const shares = mine ? state.shares : [];

  return (
    <div class="voice__main">
      <div class="voice__channel-head">
        <div class="voice__channel-title">
          <strong><Icon name="volume_up" size={18} />{channel.name}</strong>
          <small>{channel.topic && `${channel.topic} · `}{channel.bitrate / 1000} kbps Opus{channel.screenshare && " · screen sharing up to 1080p"}</small>
        </div>
        <IconButton icon="folder" label={`Files in ${channel.name}`} size="md" onClick={onFiles} />
        {mine ? (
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

      {shares.length > 0 && (
        <div class="stage" aria-label="Screen shares">
          {shares.map((share) => <ShareTile key={share.userId} share={share} />)}
        </div>
      )}

      <div
        class="chat"
        ref={scroller}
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
          const grouped = !newDay && previous.author.id === message.author.id && message.createdAt - previous.createdAt < 5 * 60_000;
          return (
            <div key={message.id}>
              {newDay && <p class="chat__day overline">{dayLabel(iso(message.createdAt))}</p>}
              <div class={`line${grouped ? " line--grouped" : ""}`} onContextMenu={(event) => messageMenu(event, message)}>
                {grouped ? <span class="line__gutter" /> : <Avatar name={message.author.username} src={message.author.avatar} size={32} round />}
                <div class="line__body">
                  {!grouped && <p class="line__meta"><strong>{message.author.username}</strong><small>{clockTime(iso(message.createdAt))}</small></p>}
                  {message.deleted
                    ? <p class="line__text line__text--gone">Message deleted</p>
                    : <p class="line__text">{message.body}{message.editedAt && <small> (edited)</small>}</p>}
                </div>
              </div>
            </div>
          );
        })}
      </div>

      <div class="chat__composer">
        {editing && (
          <p class="chat__editing">
            <Icon name="edit" size={16} />Editing your message
            <button type="button" class="link" onClick={() => { setEditing(null); setDraft(""); }}>Cancel</button>
          </p>
        )}
        <div class="chat__box">
          <textarea
            ref={field}
            rows={1}
            placeholder={`Message ${channel.name}`}
            aria-label={`Message ${channel.name}`}
            maxLength={state.messageLimit}
            value={draft}
            onInput={(event) => setDraft(event.currentTarget.value)}
            onContextMenu={(event) => openMenu(event, editEntries(event.currentTarget))}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
                event.preventDefault();
                void send();
              } else if (event.key === "Escape" && editing) {
                setEditing(null);
                setDraft("");
              }
            }}
          />
          <IconButton icon="send" label={editing ? "Save edit" : "Send message"} size="md" onClick={() => void send()} />
        </div>
      </div>
    </div>
  );
}

function VoiceStatus({ state }: { state: VoiceState }) {
  const label = { off: "Not connected", connecting: "Connecting voice", on: "Voice connected", reconnecting: "Reconnecting voice", failed: "Voice failed" }[state.media];
  return (
    <span class={`voice-status voice-status--${state.media}`} role="status" title={state.mediaError || undefined}>
      {label}
    </span>
  );
}

function ShareTile({ share }: { share: ScreenShare }) {
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => (video.current ? share.attach(video.current) : undefined), [share]);
  return (
    <figure class="stage__tile">
      <video ref={video} autoplay playsInline muted />
      <figcaption>
        <Icon name="cast" size={16} />{share.username}'s screen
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

function ChannelDialog({ voice, channel, onClose }: { voice: VoiceClient; channel: Channel; onClose: () => void }) {
  const [form, setForm] = useState({ name: channel.name, topic: channel.topic, kbps: channel.bitrate / 1000, screenshare: channel.screenshare });
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  async function save() {
    setBusy(true);
    setError("");
    try {
      await voice.updateChannel(channel.id, { name: form.name, topic: form.topic, bitrate: form.kbps * 1000, screenshare: form.screenshare });
      onClose();
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy(false);
    }
  }
  return (
    <Dialog
      title="Edit channel"
      onClose={onClose}
      footer={(
        <>
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="submit" form="voice-channel" class="button button--primary" disabled={busy}>Save</button>
        </>
      )}
    >
      <form id="voice-channel" class="voice-form" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        <div class="field">
          <label for="voice-channel-name">Name</label>
          <input id="voice-channel-name" class="input input--lg" required maxLength={40} value={form.name} onInput={(event) => setForm({ ...form, name: event.currentTarget.value })} />
        </div>
        <div class="field">
          <label for="voice-channel-topic">Topic</label>
          <input id="voice-channel-topic" class="input input--lg" maxLength={200} value={form.topic} onInput={(event) => setForm({ ...form, topic: event.currentTarget.value })} />
        </div>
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
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </form>
    </Dialog>
  );
}

/** Microphone and speaker choices. Device names appear once the microphone has been allowed. */
export function VoiceSettings({ voice, onClose }: { voice: VoiceClient; onClose: () => void }) {
  const [prefs, setPrefs] = useState<VoicePrefs>(loadVoicePrefs);
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  useEffect(() => {
    const load = () => void navigator.mediaDevices?.enumerateDevices().then(setDevices, () => undefined);
    load();
    navigator.mediaDevices?.addEventListener("devicechange", load);
    return () => navigator.mediaDevices?.removeEventListener("devicechange", load);
  }, []);
  const change = (next: VoicePrefs) => {
    setPrefs(next);
    saveVoicePrefs(next);
  };
  const options = (kind: MediaDeviceKind) => devices.filter((device) => device.kind === kind && device.deviceId && device.deviceId !== "default");
  const toggle = (key: "noiseSuppression" | "echoCancellation", label: string, hint: string) => (
    <label class="switch">
      <input type="checkbox" role="switch" checked={prefs[key]} onChange={(event) => change({ ...prefs, [key]: event.currentTarget.checked })} />
      <span class="switch__track" />
      <span class="switch__text"><span>{label}</span><small>{hint}</small></span>
    </label>
  );
  return (
    <Dialog title="Voice settings" onClose={onClose} footer={<button type="button" class="button button--primary" onClick={onClose}>Done</button>}>
      <div class="voice-form">
        <div class="field">
          <label for="voice-input">Microphone</label>
          <select id="voice-input" class="input input--lg" value={prefs.inputId} onChange={(event) => { change({ ...prefs, inputId: event.currentTarget.value }); voice.useDevice("audioinput", event.currentTarget.value); }}>
            <option value="">System default</option>
            {options("audioinput").map((device, index) => <option key={device.deviceId} value={device.deviceId}>{device.label || `Microphone ${index + 1}`}</option>)}
          </select>
        </div>
        <div class="field">
          <label for="voice-output">Speakers</label>
          <select id="voice-output" class="input input--lg" value={prefs.outputId} onChange={(event) => { change({ ...prefs, outputId: event.currentTarget.value }); voice.useDevice("audiooutput", event.currentTarget.value); }}>
            <option value="">System default</option>
            {options("audiooutput").map((device, index) => <option key={device.deviceId} value={device.deviceId}>{device.label || `Speakers ${index + 1}`}</option>)}
          </select>
        </div>
        {toggle("noiseSuppression", "Noise suppression", "Filters keyboard and background noise. Applies the next time you join a channel.")}
        {toggle("echoCancellation", "Echo cancellation", "Stops your speakers feeding back into your microphone.")}
      </div>
    </Dialog>
  );
}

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
function ClientInfoDialog({ voice, state, member, onClose }: { voice: VoiceClient; state: VoiceState; member: Member; onClose: () => void }) {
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
    </Dialog>
  );
}

const DOWNLOAD_FRAME = "voice-download";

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
  }, [channelId, changed]);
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
        {/* Downloads load here, never in the app's own window: leaving the page would drop the voice connection. Nothing in it may run. */}
        <iframe name={DOWNLOAD_FRAME} title="Downloads" sandbox="allow-downloads" hidden />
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
            {files.map((file) => (
              <li class="vfile" key={file.id}>
                <Icon name="description" />
                <span class="vfile__text">
                  <strong title={file.name}>{file.name}</strong>
                  <small>{bytes(file.size)} · {file.uploader.username} · {dayLabel(iso(file.createdAt))} {clockTime(iso(file.createdAt))}</small>
                </span>
                <a class="icon-button icon-button--md" href={voice.fileUrl(file)} target={DOWNLOAD_FRAME} aria-label={`Download ${file.name}`} title="Download">
                  <Icon name="download" />
                </a>
                {mayDelete(file) && (
                  <IconButton
                    icon="delete"
                    label={`Delete ${file.name}`}
                    size="md"
                    onClick={() => onConfirm({ title: "Delete file", body: `Delete ${file.name} for everyone on the server?`, label: "Delete", run: () => voice.deleteFile(file.id) })}
                  />
                )}
              </li>
            ))}
          </ul>
        )}
      </div>
    </Dialog>
  );
}
