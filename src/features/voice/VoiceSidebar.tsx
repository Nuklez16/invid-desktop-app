import { useRef, useState } from "preact/hooks";
import { openMenu } from "../../components/contextMenu";
import { Avatar, Icon, IconButton, OffIcon, useDismiss } from "../../components/ui";
import { addressOf } from "../../services/voice/bookmarks";
import { serverLabel, type VoiceState } from "../../services/voice/client";
import { isChannelMuted } from "../../services/voice/notifications";
import { memberColour, outranks, rolesOf, untilLabel } from "../../services/voice/permissions";
import type { Channel, Member, Role } from "../../services/voice/types";
import { Signal } from "./Chat";
import type { VoiceUi } from "./useVoiceUi";
import { DROP_ATTR, HeldMember, useMemberDrag, type MemberDrag } from "./useMemberDrag";
import { sameAddress, serverInitials, serverName } from "./util";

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
  // People in a voice channel this person can't view: listed, but not where.
  const unseen = connected ? state.members.filter((member) => member.channelId && !state.channels.some((channel) => channel.id === member.channelId)) : [];
  // Hoisted roles list their people apart, under the highest such role each holds, as Discord does.
  const hoisted = new Map<string, { role: Role; members: Member[] }>();
  const rest: Member[] = [];
  for (const member of outside) {
    const role = rolesOf(state.roles, member).find((item) => item.hoist);
    if (!role) rest.push(member);
    else {
      if (!hoisted.has(role.id)) hoisted.set(role.id, { role, members: [] });
      hoisted.get(role.id)!.members.push(member);
    }
  }
  const hoistedGroups = [...hoisted.values()].sort((a, b) => b.role.position - a.role.position);
  /** Unread and mentions for a channel's row; a muted channel shows mentions but no unread. */
  const marks = (channel: Channel) => {
    const muted = Boolean(ui.notify && isChannelMuted(ui.notify, channel.id));
    const unread = shown?.id === channel.id || muted ? 0 : state.unread[channel.id] ?? 0;
    const mentions = state.reads[channel.id]?.mentions ?? 0;
    return { muted, unread, mentions };
  };
  const badge = ({ unread, mentions }: ReturnType<typeof marks>) => (mentions > 0
    ? <span class="count count--mention" aria-label={`${mentions} ${mentions === 1 ? "mention" : "mentions"}`}>@{mentions > 99 ? "99+" : mentions}</span>
    : unread > 0 ? <span class="count count--square" aria-label={`${unread} unread`}>{unread > 99 ? "99+" : unread}</span> : null);
  // Discord's layout: text channels first, then voice channels with their people.
  const textChannels = state.channels.filter((channel) => channel.kind === "text");
  const voiceChannels = state.channels.filter((channel) => channel.kind === "voice");
  const manage = voice.can("channel.manage");
  // Holding someone and letting go over a voice channel moves them there (TeamSpeak's way):
  // people this person may move, never themselves.
  const mayMove = voice.can("member.move");
  const drag = useMemberDrag(ui.drop);
  const row = (member: Member, speaking: boolean) => (
    <MemberRow
      key={member.id}
      member={member}
      self={member.id === state.me?.id}
      movable={mayMove && member.id !== state.me?.id && outranks(state, member)}
      drag={drag}
      held={drag.held?.member.id === member.id}
      speaking={speaking}
      quality={state.quality[member.id]}
      keysChanged={state.keysChanged.includes(member.id)}
      colour={memberColour(state.roles, member)}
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
            const mark = marks(channel);
            // No drop target: nobody can be put in a channel without voice.
            return (
              <div class="channel" key={channel.id}>
                <button
                  type="button"
                  class={`channel__row${shown?.id === channel.id ? " is-selected" : ""}${mark.unread > 0 || mark.mentions > 0 ? " is-unread" : ""}${mark.muted ? " is-muted" : ""}`}
                  aria-current={shown?.id === channel.id ? "true" : undefined}
                  title={channel.topic ? `${channel.name}: ${channel.topic}` : channel.name}
                  onClick={() => ui.select(channel.id)}
                  onContextMenu={(event) => ui.channelMenu(event, channel)}
                >
                  <Icon name="tag" size={18} />
                  <span class="channel__name">{channel.name}</span>
                  {mark.muted && <span class="channel__muted" title="Muted"><Icon name="notifications_off" size={14} /></span>}
                  {badge(mark)}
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
            const mark = marks(channel);
            // Visible but not joinable: a lock, and double-click does nothing.
            const locked = !voice.canIn(channel.id, "voice.connect");
            return (
              <div class={`channel${drag.over === channel.id ? " is-drop" : ""}`} key={channel.id} {...{ [DROP_ATTR]: channel.id }}>
                <button
                  type="button"
                  class={`channel__row${shown?.id === channel.id ? " is-selected" : ""}${mine ? " is-mine" : ""}${mark.unread > 0 || mark.mentions > 0 ? " is-unread" : ""}${mark.muted ? " is-muted" : ""}`}
                  aria-current={shown?.id === channel.id ? "true" : undefined}
                  title={mine ? channel.name : locked ? `${channel.name}: you can't join this channel` : `${channel.name}: double-click to join`}
                  onClick={() => ui.select(channel.id)}
                  onDblClick={() => { if (!mine && !locked) ui.join(channel); }}
                  onContextMenu={(event) => ui.channelMenu(event, channel)}
                >
                  <Icon name="volume_up" size={18} />
                  <span class="channel__name">{channel.name}</span>
                  {locked && <span class="channel__lock" title="You can't join this channel" aria-label="locked"><Icon name="lock" size={14} /></span>}
                  {channel.isDefault && <span class="channel__default" title="Default channel"><Icon name="star" size={14} /></span>}
                  {mark.muted && <span class="channel__muted" title="Muted"><Icon name="notifications_off" size={14} /></span>}
                  {badge(mark)}
                </button>
                {inside.length > 0 && (
                  <ul class="channel__members">
                    {inside.map((member) => row(member, mine && state.speaking.includes(member.id)))}
                  </ul>
                )}
              </div>
            );
          })}
          {unseen.length > 0 && (
            <div class="channel">
              <p class="channel__label overline">In a channel you can't see</p>
              <ul class="channel__members">
                {unseen.map((member) => row(member, false))}
              </ul>
            </div>
          )}
          {hoistedGroups.map(({ role, members }) => (
            <div class="channel" key={role.id}>
              <p class="channel__label overline" style={role.colour ? { color: role.colour } : undefined}>{role.name} — {members.length}</p>
              <ul class="channel__members" aria-label={role.name}>
                {members.map((member) => row(member, false))}
              </ul>
            </div>
          ))}
          {rest.length > 0 && (
            <div class="channel">
              <p class="channel__label overline">Not in a channel</p>
              <ul class="channel__members">
                {rest.map((member) => row(member, false))}
              </ul>
            </div>
          )}
          {drag.held && <HeldMember held={drag.held} />}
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

function MemberRow({ member, self, movable, drag, held, speaking, quality, keysChanged, colour, onMenu }: {
  member: Member;
  self: boolean;
  /** Can be held and dropped into another voice channel. */
  movable: boolean;
  drag: MemberDrag;
  held: boolean;
  speaking: boolean;
  quality?: VoiceState["quality"][number];
  keysChanged: boolean;
  colour?: string;
  onMenu: (event: MouseEvent, member: Member) => void;
}) {
  const timedOut = typeof member.timeoutUntil === "number" && member.timeoutUntil > Date.now();
  const status = [member.away && "away", timedOut && "timed out", member.serverMuted && "muted by an admin", member.deafened && "deafened", member.muted && !member.deafened && "muted", speaking && "talking", keysChanged && "security keys changed"].filter(Boolean).join(", ");
  return (
    <li>
      <button
        type="button"
        class={`vmember${speaking ? " is-speaking" : ""}${member.away ? " is-away" : ""}${held ? " is-held" : ""}`}
        title={member.away ? `Away${member.awayMessage ? `: ${member.awayMessage}` : ""}` : undefined}
        aria-label={status ? `${member.username}, ${status}` : member.username}
        draggable={false}
        // The avatar is an image the browser would drag itself, cancelling the hold.
        onDragStart={(event) => event.preventDefault()}
        data-movable={movable ? "true" : undefined}
        onPointerDown={movable ? (event) => drag.press(event, member) : undefined}
        onClick={(event) => {
          if (!drag.swallowClick()) onMenu(event, member);
        }}
        onContextMenu={(event) => onMenu(event, member)}
      >
        <Avatar name={member.username} src={member.avatar} size={24} round />
        <span class="vmember__name" style={colour ? { color: colour } : undefined}>{member.username}{self && " (you)"}</span>
        {timedOut && <span class="vmember__flag is-timeout" title={`Timed out until ${untilLabel(member.timeoutUntil!)}`}><Icon name="timer" size={14} /></span>}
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
