import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { toast } from "../../components/toast";
import { Avatar, Icon, IconButton, OffIcon, useDismiss } from "../../components/ui";
import { addressOf, type Bookmark } from "../../services/voice/bookmarks";
import { categoryIcon, groupChannels, loadCollapsed, nudgedIds, saveCollapsed } from "../../services/voice/channelList";
import { hasFeature, serverLabel, type VoiceState } from "../../services/voice/client";
import { isChannelMuted } from "../../services/voice/notifications";
import { memberColour, outranks, rolesOf, untilLabel } from "../../services/voice/permissions";
import type { Channel, Member, Role } from "../../services/voice/types";
import { Signal } from "./Chat";
import { connectionView } from "./ConnectionPane";
import { CHANNEL_ATTR, useChannelDrag } from "./useChannelDrag";
import type { VoiceUi } from "./useVoiceUi";
import { DROP_ATTR, HeldMember, useMemberDrag, type MemberDrag } from "./useMemberDrag";
import { act, sameAddress, serverInitials, serverName } from "./util";

/** Voice mode's sidebar: the server on screen, a switcher for saved servers, and its channels and people. */
export function VoiceSidebar({ ui }: { ui: VoiceUi }) {
  const { voice, state, viewed, here, ended, shown } = ui;
  const [switcher, setSwitcher] = useState(false);
  const head = useRef<HTMLElement>(null);
  const switchButton = useRef<HTMLButtonElement>(null);
  useDismiss(switcher, () => setSwitcher(false), head);
  const connected = here && state.phase === "connected" && Boolean(state.me);
  const name = here ? serverLabel(state) : viewed ? serverName(viewed) : "Voice servers";
  const address = viewed ? addressOf(viewed) : "";
  // Connecting, reconnecting or ended: the connection pane's state, in brief.
  // On the live server it is never null unless connected, so `here` needs no case of its own below.
  const brief = !connected && (here || ended) ? connectionView(state, ended, name, address) : null;
  const sub = !viewed ? "No saved servers yet"
    : connected ? `${state.members.length} online${state.service !== "running" ? " · voice is offline" : ""}`
      : brief ? brief.sub
        : `Saved server · ${address}`;
  const pick = (action: () => void) => () => {
    setSwitcher(false);
    action();
  };
  // The saved server on screen, for "Connect on startup".
  const startupServer = viewed ? ui.saved.find((server) => sameAddress(server, viewed)) : undefined;
  const isLive = (server: Bookmark) => state.phase !== "idle" && sameAddress(server, state.address);
  // The switcher's "Manage this server" items, for the server on screen while connected to it.
  const me = state.me;
  const manageServer = connected ? [
    voice.can("role.manage") && { icon: "shield_person", label: "Roles", run: () => ui.setAsk({ kind: "roles" }) },
    voice.can("member.ban") && { icon: "gavel", label: "Bans", run: () => ui.setAsk({ kind: "bans" }) },
    me && !me.admin && {
      icon: "verified_user",
      label: "Use privilege key",
      run: () => ui.setAsk({
        kind: "text", title: "Use privilege key", label: "Privilege key", action: "Redeem", maxLength: 64,
        run: async (key) => {
          await voice.redeemKey(key);
          toast("You're an admin", `You can now manage ${serverLabel(state)}.`);
        },
      }),
    },
  ].filter((item) => Boolean(item)) as { icon: string; label: string; run: () => void }[] : [];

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
  // Discord's layout: text channels first, then voice channels with their people; then each category.
  const categories = hasFeature(state, "categories") ? state.categories : [];
  const list = groupChannels(state.channels, categories);
  const manage = voice.can("channel.manage");

  // Folded categories, remembered per server.
  const serverId = state.server?.id;
  // Read at once, so folded categories don't open for a frame; again when the server changes.
  const [collapsed, setCollapsed] = useState<string[]>(() => (serverId ? loadCollapsed(serverId) : []));
  useEffect(() => setCollapsed(serverId ? loadCollapsed(serverId) : []), [serverId]);
  const fold = (categoryId: string) => {
    const next = collapsed.includes(categoryId) ? collapsed.filter((id) => id !== categoryId) : [...collapsed, categoryId];
    setCollapsed(next);
    // Categories deleted since are forgotten.
    if (serverId) saveCollapsed(serverId, next.filter((id) => categories.some((category) => category.id === id)));
  };

  // Dragging a channel row, or Alt+Up/Down on it, reorders it within its group.
  const reorder = (ids: string[]) => act("Couldn't move the channel", voice.reorderChannels(ids));
  const channelDrag = useChannelDrag(state.channels, categories, reorder);
  /** The row Alt+Arrow moved, to focus again once the new order arrives and the row is redrawn. */
  const refocus = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!refocus.current) return;
    document.querySelector<HTMLElement>(`[${CHANNEL_ATTR}="${CSS.escape(refocus.current)}"] .channel__row`)?.focus();
    refocus.current = null;
  }, [state.channels]);
  const nudge = (event: KeyboardEvent, channel: Channel) => {
    if (!manage || !event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
    event.preventDefault();
    const ids = nudgedIds(state.channels, categories, channel.id, event.key === "ArrowUp" ? -1 : 1);
    if (!ids) return;
    refocus.current = channel.id;
    // Refused, the order stays and no channels event may come; a later one must not take the focus.
    act("Couldn't move the channel", voice.reorderChannels(ids).catch((failure) => {
      if (refocus.current === channel.id) refocus.current = null;
      throw failure;
    }));
  };
  /** Classes for a channel's block while channels are being dragged. */
  const dragClass = (channel: Channel) => (channelDrag.dragging === channel.id ? " is-dragged" : "")
    + (channelDrag.drop?.id === channel.id ? ` is-${channelDrag.drop.edge}` : "");
  const rowProps = (channel: Channel) => ({
    onPointerDown: manage ? (event: PointerEvent) => channelDrag.press(event, channel) : undefined,
    onClick: () => { if (!channelDrag.swallowClick()) ui.select(channel.id); },
    onKeyDown: (event: KeyboardEvent) => nudge(event, channel),
    onContextMenu: (event: MouseEvent) => ui.channelMenu(event, channel),
    "aria-keyshortcuts": manage ? "Alt+ArrowUp Alt+ArrowDown" : undefined,
  });

  // Holding someone and letting go over a voice channel moves them there (TeamSpeak's way):
  // people this person may move, never themselves.
  const mayMove = voice.can("member.move");
  const drag = useMemberDrag(ui.drop);
  const row = (member: Member, inChannel: boolean) => (
    <MemberRow
      key={member.id}
      member={member}
      self={member.id === state.me?.id}
      // Listed in voice, but on another of this person's devices: this one isn't in the channel.
      elsewhere={member.id === state.me?.id && Boolean(member.channelId) && member.channelId === state.voiceElsewhere && member.channelId !== state.channelId}
      movable={mayMove && member.id !== state.me?.id && outranks(state, member)}
      drag={drag}
      held={drag.held?.member.id === member.id}
      watch={inChannel ? voice : undefined}
      quality={state.quality[member.id]}
      keysChanged={state.keysChanged.includes(member.id)}
      // Your own name keeps the theme's colour; others show their role's.
      colour={member.id === state.me?.id ? undefined : memberColour(state.roles, member)}
      onMenu={ui.memberMenu}
    />
  );

  const textRow = (channel: Channel) => {
    const mark = marks(channel);
    // No drop target for people: nobody can be put in a channel without voice.
    return (
      <div class={`channel${dragClass(channel)}`} key={channel.id} {...{ [CHANNEL_ATTR]: channel.id }}>
        <button
          type="button"
          class={`channel__row${shown?.id === channel.id ? " is-selected" : ""}${mark.unread > 0 || mark.mentions > 0 ? " is-unread" : ""}${mark.muted ? " is-muted" : ""}`}
          aria-current={shown?.id === channel.id ? "true" : undefined}
          title={channel.topic ? `${channel.name}: ${channel.topic}` : channel.name}
          {...rowProps(channel)}
        >
          <Icon name="tag" size={18} />
          <span class="channel__name">{channel.name}</span>
          {mark.muted && <span class="channel__muted" title="Muted"><Icon name="notifications_off" size={14} /></span>}
          {badge(mark)}
        </button>
      </div>
    );
  };
  const voiceRow = (channel: Channel) => {
    const inside = state.members.filter((member) => member.channelId === channel.id);
    const mine = state.channelId === channel.id;
    const mark = marks(channel);
    // Visible but not joinable: a lock, and double-click does nothing.
    const locked = !voice.canIn(channel.id, "voice.connect");
    const limit = hasFeature(state, "channel.limit") ? channel.userLimit ?? 0 : 0;
    return (
      <div class={`channel${drag.over === channel.id ? " is-drop" : ""}${dragClass(channel)}`} key={channel.id} {...{ [DROP_ATTR]: channel.id, [CHANNEL_ATTR]: channel.id }}>
        <button
          type="button"
          class={`channel__row${shown?.id === channel.id ? " is-selected" : ""}${mine ? " is-mine" : ""}${mark.unread > 0 || mark.mentions > 0 ? " is-unread" : ""}${mark.muted ? " is-muted" : ""}`}
          aria-current={shown?.id === channel.id ? "true" : undefined}
          title={mine ? channel.name : locked ? `${channel.name}: you can't join this channel` : `${channel.name}: double-click to join`}
          onDblClick={() => { if (!mine && !locked) ui.join(channel); }}
          {...rowProps(channel)}
        >
          <Icon name="volume_up" size={18} />
          <span class="channel__name">{channel.name}</span>
          {locked && <span class="channel__lock" title="You can't join this channel" aria-label="locked"><Icon name="lock" size={14} /></span>}
          {channel.isDefault && <span class="channel__default" title="Default channel"><Icon name="star" size={14} /></span>}
          {mark.muted && <span class="channel__muted" title="Muted"><Icon name="notifications_off" size={14} /></span>}
          {limit > 0 && <span class="channel__limit" aria-label={`${inside.length} of ${limit} places taken`}>{inside.length}/{limit}</span>}
          {badge(mark)}
        </button>
        {inside.length > 0 && (
          <ul class="channel__members">
            {inside.map((member) => row(member, mine))}
          </ul>
        )}
      </div>
    );
  };

  const looseText = list.loose.text.length > 0 || manage;
  const looseVoice = list.loose.voice.length > 0 || manage || list.categories.length === 0;
  return (
    <>
      <header class="vserver" ref={head}>
        <button type="button" class="vserver__switch" ref={switchButton} aria-expanded={switcher} aria-haspopup="menu" title="Switch server" onClick={() => setSwitcher(!switcher)}>
          <span class="vserver__text">
            <span class="vserver__name">
              {connected && <span class="vserver__dot" role="img" aria-label="Connected" title="Connected" />}
              {brief?.dot && (
                <span class={`vserver__dot vserver__dot--${brief.tone}${brief.tone === "danger" ? "" : " is-pulsing"}`} role="img" aria-label={brief.dot} title={brief.dot} />
              )}
              <strong>{name}</strong>
            </span>
            <small class={brief?.tone === "danger" && ended?.kind === "gave_up" ? "vserver__sub--danger" : undefined}>{sub}</small>
          </span>
          <Icon name="unfold_more" size={20} class="vserver__unfold" />
        </button>
        {switcher && (
          <div class="popover vswitcher" role="menu" aria-label="Voice servers">
            {ui.saved.length > 0 && <p class="vswitcher__label overline">Saved servers</p>}
            {ui.saved.map((server) => (
              <div class="vswitcher__row" key={addressOf(server)}>
                <button type="button" role="menuitem" class="vswitcher__server" onClick={pick(() => ui.view(server))}>
                  <span class="vtile vtile--sm">{serverInitials(serverName(server))}</span>
                  <span class="vswitcher__text"><strong>{serverName(server)}</strong><small>{addressOf(server)}</small></span>
                  {isLive(server) && <span class={`vswitcher__live${state.phase === "connected" ? "" : " is-waiting"}`}>{state.phase === "connected" ? "Connected" : state.phase === "reconnecting" ? "Reconnecting" : "Connecting"}</span>}
                  {sameAddress(server, viewed) && <Icon name="check" size={16} class="vswitcher__check" />}
                </button>
                {ui.saved.length > 1 && (
                  <button
                    type="button"
                    role="menuitem"
                    class="vswitcher__remove"
                    aria-label={`Remove ${serverName(server)} from saved servers`}
                    title={`Remove ${serverName(server)} from saved servers`}
                    onClick={pick(() => {
                      // This button unmounts with the switcher; park focus on the switcher so the dialog hands it back there.
                      switchButton.current?.focus();
                      ui.askRemove(server);
                    })}
                  >
                    <Icon name="bookmark_remove" size={18} />
                  </button>
                )}
              </div>
            ))}
            {ui.saved.length > 0 && <span class="menu__rule" />}
            <button type="button" role="menuitem" class="menu__item" onClick={pick(() => ui.connect())}>
              <Icon name="add" size={18} />Connect to a server…
            </button>
            {startupServer && (
              <button
                type="button"
                role="menuitemcheckbox"
                aria-checked={Boolean(startupServer.startup)}
                class="menu__item"
                title="Connects when Invid Desktop opens, unless you were in another server when it closed: then it goes back there."
                onClick={pick(() => ui.setStartup(startupServer, !startupServer.startup))}
              >
                <Icon name={startupServer.startup ? "check_box" : "check_box_outline_blank"} size={18} />
                <span>Connect to {serverName(startupServer)} on startup</span>
              </button>
            )}
            {manageServer.length > 0 && (
              <>
                <span class="menu__rule" />
                <p class="vswitcher__label overline">Manage this server</p>
                {manageServer.map((item) => (
                  <button type="button" role="menuitem" class="menu__item" key={item.label} onClick={pick(item.run)}>
                    <Icon name={item.icon} size={18} />{item.label}
                  </button>
                ))}
              </>
            )}
          </div>
        )}
      </header>

      {connected ? (
        <nav class="vchannels" aria-label="Channels">
          {looseText && (
            <div class="vchannels__head">
              <span class="overline">Text channels</span>
              {manage && <IconButton icon="add" label="Create text channel" iconSize={18} onClick={() => ui.createChannel("text")} />}
            </div>
          )}
          {list.loose.text.map(textRow)}
          {looseVoice && (
            <div class={`vchannels__head${looseText ? " vchannels__head--next" : ""}`}>
              <span class="overline">Voice channels</span>
              {manage && <IconButton icon="add" label="Create voice channel" iconSize={18} onClick={() => ui.createChannel("voice")} />}
            </div>
          )}
          {list.loose.voice.map(voiceRow)}
          {list.categories.map(({ category, text, voice: voiced }) => {
            const empty = text.length === 0 && voiced.length === 0;
            // Without channel.manage an empty category is just a heading over nothing.
            if (empty && !manage) return null;
            const open = !collapsed.includes(category.id);
            // Folded, it still shows the voice channel you are in and channels that mention you.
            const keep = (channel: Channel) => open || state.channelId === channel.id || (state.reads[channel.id]?.mentions ?? 0) > 0;
            return (
              <div class="vcategory" key={category.id}>
                <div class="vchannels__head vcategory__head">
                  <button
                    type="button"
                    class="vcategory__toggle"
                    aria-expanded={open}
                    onClick={() => fold(category.id)}
                    onContextMenu={manage ? (event) => ui.categoryMenu(event, category) : undefined}
                  >
                    <CategoryGlyph image={category.image ? voice.categoryImageUrl(category.image) : null} icon={category.icon} />
                    <span class="vcategory__name">{category.name}</span>
                    <Icon name={open ? "expand_more" : "chevron_right"} size={16} />
                  </button>
                  {manage && <IconButton icon="add" label={`Create channel in ${category.name}`} iconSize={18} onClick={() => ui.createChannel("text", category.id)} />}
                </div>
                {open && empty && <p class="vcategory__empty">No channels yet. Use + to add one.</p>}
                {text.filter(keep).map(textRow)}
                {voiced.filter(keep).map(voiceRow)}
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
      ) : brief ? (
        <div class="vchannels vchannels--empty">
          <span class={`overline vchannels__state vchannels__state--${brief.tone}`}>{brief.label}</span>
          <span>{brief.text}</span>
        </div>
      ) : (
        <div class="vchannels vchannels--empty">
          <span class="overline">Not connected</span>
          <span>Channels and people show once you connect.</span>
        </div>
      )}
    </>
  );
}

/** A category's custom icon from the server's panel, or its Material Symbol when it has none or the image won't load. */
function CategoryGlyph({ image, icon }: { image: string | null; icon: string }) {
  const [failed, setFailed] = useState<string | null>(null);
  if (!image || failed === image) return <Icon name={categoryIcon(icon)} size={16} />;
  return <img class="vcategory__image" src={image} alt="" draggable={false} onError={() => setFailed(image)} />;
}

function MemberRow({ member, self, elsewhere, movable, drag, held, watch, quality, keysChanged, colour, onMenu }: {
  member: Member;
  self: boolean;
  /** This person's own row, in voice on another of their devices, not this one. */
  elsewhere: boolean;
  /** Can be held and dropped into another voice channel. */
  movable: boolean;
  drag: MemberDrag;
  held: boolean;
  watch?: VoiceUi["voice"];
  quality?: VoiceState["quality"][number];
  keysChanged: boolean;
  colour?: string;
  onMenu: (event: MouseEvent, member: Member) => void;
}) {
  const [speaking, setSpeaking] = useState(() => !!watch?.state.speaking.includes(member.id));
  useLayoutEffect(() => {
    const update = () => setSpeaking(!!watch?.state.speaking.includes(member.id));
    update();
    return watch?.subscribe((change) => {
      if (change.speaking) update();
    });
  }, [watch, member.id]);
  const timedOut = typeof member.timeoutUntil === "number" && member.timeoutUntil > Date.now();
  const status = [elsewhere && "in voice on your other device, not this one", member.away && "away", timedOut && "timed out", member.serverMuted && "muted by an admin", member.deafened && "deafened", member.muted && !member.deafened && "muted", speaking && "talking", keysChanged && "security keys changed"].filter(Boolean).join(", ");
  return (
    <li>
      <button
        type="button"
        class={`vmember${speaking ? " is-speaking" : ""}${member.away ? " is-away" : ""}${elsewhere ? " is-elsewhere" : ""}${held ? " is-held" : ""}`}
        title={elsewhere ? "In voice on your other device. Use Take voice back in the voice bar to join here." : member.away ? `Away${member.awayMessage ? `: ${member.awayMessage}` : ""}` : undefined}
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
        {elsewhere && <span class="vmember__device"><Icon name="devices" size={14} />Other device</span>}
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
