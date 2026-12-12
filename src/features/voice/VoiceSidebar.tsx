import { useRef, useState } from "preact/hooks";
import { openMenu } from "../../components/contextMenu";
import { Avatar, Icon, IconButton, OffIcon, useDismiss } from "../../components/ui";
import { addressOf } from "../../services/voice/bookmarks";
import { serverLabel, type VoiceState } from "../../services/voice/client";
import type { Member } from "../../services/voice/types";
import { Signal } from "./Chat";
import type { VoiceUi } from "./useVoiceUi";
import { MEMBER_DRAG, sameAddress, serverInitials, serverName } from "./util";

/** Voice mode's sidebar: the server on screen, a switcher for saved servers, and its channels and people. */
export function VoiceSidebar({ ui }: { ui: VoiceUi }) {
  const { voice, state, viewed, here, shown } = ui;
  const [switcher, setSwitcher] = useState(false);
  const head = useRef<HTMLElement>(null);
  useDismiss(switcher, () => setSwitcher(false), head);
  const connected = here && state.phase === "connected" && Boolean(state.me);
  const name = here ? serverLabel(state) : viewed ? serverName(viewed) : "Voice servers";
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
  const row = (member: Member, speaking: boolean) => (
    <MemberRow
      key={member.id}
      member={member}
      self={member.id === state.me?.id}
      draggable={mayMove || member.id === state.me?.id}
      speaking={speaking}
      quality={state.quality[member.id]}
      keysChanged={state.keysChanged.includes(member.id)}
      onMenu={ui.memberMenu}
    />
  );

  return (
    <>
      <header class="vserver" ref={head}>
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
                  <span class="vtile vtile--sm">{serverInitials(serverName(server))}</span>
                  <span class="vswitcher__text"><strong>{serverName(server)}</strong><small>{addressOf(server)}</small></span>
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
                    {inside.map((member) => row(member, mine && state.speaking.includes(member.id)))}
                  </ul>
                )}
              </div>
            );
          })}
          {outside.length > 0 && (
            <div class={`channel${dragOver === "outside" ? " is-drop" : ""}`} {...dropTarget("outside", null)}>
              <p class="channel__label overline">Not in a channel</p>
              <ul class="channel__members">
                {outside.map((member) => row(member, false))}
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

function MemberRow({ member, self, draggable, speaking, quality, keysChanged, onMenu }: {
  member: Member;
  self: boolean;
  draggable: boolean;
  speaking: boolean;
  quality?: VoiceState["quality"][number];
  keysChanged: boolean;
  onMenu: (event: MouseEvent, member: Member) => void;
}) {
  const status = [member.away && "away", member.serverMuted && "muted by an admin", member.deafened && "deafened", member.muted && !member.deafened && "muted", speaking && "talking", keysChanged && "security keys changed"].filter(Boolean).join(", ");
  return (
    <li>
      <button
        type="button"
        class={`vmember${speaking ? " is-speaking" : ""}${member.away ? " is-away" : ""}`}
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
        <span class="vmember__name">{member.username}{self && " (you)"}</span>
        {member.away && <span class="vmember__flag" title={member.awayMessage || "Away"}><Icon name="schedule" size={14} /></span>}
        {member.admin && <span class="vmember__admin" title="Admin"><Icon name="shield" size={14} /></span>}
        {member.serverMuted && <span class="vmember__flag is-server"><OffIcon name="mic" size={14} /></span>}
        {!member.serverMuted && member.muted && <span class="vmember__flag"><OffIcon name="mic" size={14} /></span>}
        {member.deafened && <span class="vmember__flag"><Icon name="volume_off" size={14} /></span>}
        {keysChanged && <span class="vmember__flag is-keys" title="Security keys changed. Check their security code in Client info."><Icon name="warning" size={14} /></span>}
        <Signal quality={quality} />
      </button>
    </li>
  );
}
