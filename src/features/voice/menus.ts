// The right-click menus of Voice mode: a channel, a person and the server.

import { openSite, profilePath } from "../../app/native";
import type { Confirm } from "../../components/confirm";
import { openMenu } from "../../components/contextMenu";
import { toast } from "../../components/toast";
import { loadVoicePrefs, saveVoicePrefs } from "../../services/voice/bookmarks";
import { serverLabel, type VoiceClient, type VoiceState } from "../../services/voice/client";
import {
  CHANNEL_NOTIFY_LEVELS, channelNotifyPrefs, loadServerNotifyPrefs, updateChannelNotifyPrefs, updateServerNotifyPrefs,
} from "../../services/voice/notifications";
import { canServer, isAdmin, outranks, untilLabel } from "../../services/voice/permissions";
import { POKE_TEXT_MAX } from "../../services/voice/e2ee";
import type { Channel, ChannelKind, Member } from "../../services/voice/types";
import type { Ask } from "./useVoiceUi";
import { act } from "./util";

interface MenuContext {
  voice: VoiceClient;
  state: VoiceState;
  join: (channel: Channel) => void;
  createChannel: (kind?: ChannelKind) => void;
  setAsk: (ask: Ask | null) => void;
  setConfirm: (confirm: Confirm | null) => void;
}

/** Silences or restores one person for this person alone. */
function hear(userId: number, muted: boolean) {
  const prefs = loadVoicePrefs();
  saveVoicePrefs({ ...prefs, mutedUsers: muted ? [...prefs.mutedUsers, userId] : prefs.mutedUsers.filter((id) => id !== userId) });
}

/** A channel's notification settings, opened in place of the channel menu (the menu has no submenus). */
function notificationsMenu(state: VoiceState, event: MouseEvent, channel: Channel) {
  const serverId = state.server?.id;
  if (!serverId) return;
  const own = channelNotifyPrefs(loadServerNotifyPrefs(serverId), channel.id);
  openMenu(event, [
    ...CHANNEL_NOTIFY_LEVELS.map((level) => ({
      icon: own.level === level.id ? "radio_button_checked" : "radio_button_unchecked",
      label: level.id === "default" ? "Default" : level.label,
      hint: level.id === "default" ? `Server: ${({ all: "All", mentions: "@mentions", nothing: "Nothing" } as const)[loadServerNotifyPrefs(serverId).level]}` : undefined,
      run: () => void updateChannelNotifyPrefs(serverId, channel.id, { level: level.id }),
    })),
    "rule" as const,
    own.muted
      ? { icon: "notifications_active", label: "Unmute channel", run: () => void updateChannelNotifyPrefs(serverId, channel.id, { muted: false }) }
      : { icon: "notifications_off", label: "Mute channel", run: () => void updateChannelNotifyPrefs(serverId, channel.id, { muted: true }) },
  ]);
}

/** Time-out lengths offered on a person's menu, in minutes (the server takes up to a week). */
const TIMEOUTS: { label: string; minutes: number }[] = [
  { label: "5 minutes", minutes: 5 },
  { label: "1 hour", minutes: 60 },
  { label: "1 day", minutes: 1440 },
  { label: "1 week", minutes: 10080 },
];

function timeoutMenu({ voice, setAsk }: MenuContext, event: MouseEvent, member: Member) {
  const out = typeof member.timeoutUntil === "number" && member.timeoutUntil > Date.now();
  const run = (minutes: number) => act(minutes ? `Couldn't time out ${member.username}` : "Couldn't remove the time-out", voice.timeout(member.id, minutes));
  openMenu(event, [
    ...TIMEOUTS.map((item) => ({ icon: "timer", label: item.label, run: () => run(item.minutes) })),
    {
      icon: "edit",
      label: "Custom…",
      run: () => setAsk({
        kind: "text", title: `Time out ${member.username}`, label: "Minutes (1 to 10080)", action: "Time out", maxLength: 5,
        run: async (value) => {
          const minutes = Number(value);
          if (!Number.isInteger(minutes) || minutes < 1 || minutes > 10080) throw new Error("Enter a whole number of minutes from 1 to 10080 (a week).");
          await voice.timeout(member.id, minutes);
        },
      }),
    },
    out && "rule" as const,
    out && { icon: "hourglass_empty", label: "Remove time-out", run: () => run(0) },
  ]);
}

export function channelMenu({ voice, state, join, setAsk, setConfirm }: MenuContext, event: MouseEvent, channel: Channel) {
  const manage = voice.can("channel.manage");
  const mayJoin = voice.canIn(channel.id, "voice.connect");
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
      : { icon: mayJoin ? "volume_up" : "lock", label: "Join channel", disabled: state.service !== "running" || !mayJoin, run: () => join(channel) }),
    { icon: "folder", label: "Files", run: () => setAsk({ kind: "files", channelId: channel.id }) },
    { icon: "notifications", label: "Notifications…", run: (click) => notificationsMenu(state, click, channel) },
    "rule",
    manage && { icon: "edit", label: "Edit channel", run: () => setAsk({ kind: "channel", channel }) },
    manage && { icon: "lock", label: "Permissions", run: () => setAsk({ kind: "permissions", channel }) },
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

export function memberMenu(context: MenuContext, event: MouseEvent, member: Member) {
  const { voice, state, setAsk } = context;
  const me = state.me;
  const self = member.id === me?.id;
  // Nobody acts on someone at or above their own highest role, unless they are an Admin.
  const over = outranks(state, member);
  const roleManager = canServer(state, "role.manage") && (over || (self && isAdmin(state)));
  const timedOutNow = typeof member.timeoutUntil === "number" && member.timeoutUntil > Date.now();
  const reason = (title: string, action: string, run: (value: string) => Promise<unknown>) =>
    setAsk({ kind: "text", title, label: "Reason (optional)", action, optional: true, maxLength: 200, run });
  openMenu(event, [
    { icon: "info", label: "Client info", run: () => setAsk({ kind: "info", member }) },
    { icon: "person", label: "View profile", run: () => openSite(profilePath(member.id)) },
    !self && (loadVoicePrefs().mutedUsers.includes(member.id)
      ? { icon: "volume_up", label: "Unmute for me", run: () => hear(member.id, false) }
      : { icon: "volume_off", label: "Mute for me", run: () => hear(member.id, true) }),
    !self && { icon: "tune", label: "Volume", run: () => setAsk({ kind: "volume", member }) },
    !self && voice.can("member.poke") && {
      icon: "notifications_active",
      label: "Poke…",
      run: () => setAsk({
        kind: "text", title: `Poke ${member.username}`, label: "Note (optional)", action: "Poke", optional: true, maxLength: POKE_TEXT_MAX,
        run: async (note) => {
          await voice.poke(member.id, note);
          toast("Poked", `${member.username} gets your poke.`);
        },
      }),
    },
    self && (state.away
      ? { icon: "schedule", label: "Come back", run: () => voice.setAway(false) }
      : { icon: "schedule", label: "Set away", run: () => setAsk({ kind: "text", title: "Set away", label: "Away message (optional)", action: "Go away", optional: true, maxLength: 80, run: async (message) => voice.setAway(true, message) }) }),
    "rule",
    !self && over && voice.can("member.move") && Boolean(state.channelId) && member.channelId !== state.channelId && {
      icon: "swap_horiz", label: "Move to my channel", run: () => act("Couldn't move them", voice.move(member.id, state.channelId)),
    },
    !self && over && voice.can("member.move") && Boolean(member.channelId) && {
      icon: "logout", label: "Remove from channel", run: () => act("Couldn't move them", voice.move(member.id, null)),
    },
    (over || (self && isAdmin(state))) && voice.can("member.mute") && {
      icon: "mic",
      label: member.serverMuted ? "Remove server mute" : "Server mute",
      run: () => act("Couldn't change the mute", voice.serverMute(member.id, !member.serverMuted)),
    },
    !self && over && voice.can("member.mute") && {
      icon: "timer",
      label: timedOutNow ? `Time out (until ${untilLabel(member.timeoutUntil!)})…` : "Time out…",
      run: (click) => timeoutMenu(context, click, member),
    },
    roleManager && { icon: "shield", label: "Roles…", run: () => setAsk({ kind: "memberRoles", member }) },
    "rule",
    !self && over && voice.can("member.kick") && {
      icon: "person_remove", label: "Kick", danger: true, run: () => reason(`Kick ${member.username}`, "Kick", (value) => voice.kick(member.id, value)),
    },
    !self && over && voice.can("member.ban") && {
      icon: "block", label: "Ban", danger: true, run: () => reason(`Ban ${member.username}`, "Ban", (value) => voice.ban(member.id, value)),
    },
  ]);
}

export function serverMenu({ voice, state, createChannel, setAsk }: MenuContext, event: MouseEvent) {
  const me = state.me;
  const serverId = state.server?.id;
  const muted = serverId ? loadServerNotifyPrefs(serverId).muted : false;
  openMenu(event, [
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
    voice.can("channel.manage") && { icon: "add", label: "Create channel", run: () => createChannel() },
    voice.can("role.manage") && { icon: "shield_person", label: "Roles", run: () => setAsk({ kind: "roles" }) },
    voice.can("member.ban") && { icon: "gavel", label: "Bans", run: () => setAsk({ kind: "bans" }) },
    Boolean(serverId) && (muted
      ? { icon: "notifications_active", label: "Unmute server", run: () => void updateServerNotifyPrefs(serverId!, { muted: false }) }
      : { icon: "notifications_off", label: "Mute server", run: () => void updateServerNotifyPrefs(serverId!, { muted: true }) }),
    { icon: "settings", label: "Voice settings", run: () => setAsk({ kind: "settings" }) },
    "rule",
    { icon: "link_off", label: "Disconnect", danger: true, run: () => void voice.disconnect() },
  ]);
}
