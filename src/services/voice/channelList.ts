// The voice sidebar's channel list: channels grouped under the categories, the
// order a drag or Alt+Arrow makes, and which categories are folded away.
// Plain functions, so they can be tested without the screen.

import { CATEGORY_ICONS, type Category, type Channel, type ChannelKind } from "./types.ts";

/** The channels of one category (or of none), text and voice apart. */
export interface ChannelGroup {
  text: Channel[];
  voice: Channel[];
}

interface ChannelList {
  /** Channels under no category, listed under "Text channels" and "Voice channels". */
  loose: ChannelGroup;
  /** Each category in position order, with its text channels and then its voice channels. */
  categories: (ChannelGroup & { category: Category })[];
}

/** The words each category icon is read out as (the server takes these icons only). */
export const CATEGORY_ICON_LABELS: Record<(typeof CATEGORY_ICONS)[number], string> = {
  folder: "Folder", sports_esports: "Games", emoji_events: "Trophy", campaign: "Announcements",
  groups: "People", shield: "Shield", school: "Coaching", videocam: "Video",
  mic: "Mic", star: "Star", bolt: "Bolt", local_fire_department: "Fire",
  military_tech: "Medal", calendar_month: "Calendar", coffee: "Off-topic", lock: "Private",
};

/** A category's icon as the sidebar draws it: one it doesn't know shows as a folder. */
export const categoryIcon = (icon: string) => ((CATEGORY_ICONS as readonly string[]).includes(icon) ? icon : "folder");

/** The category a channel is listed under, or null for none; a category the server no longer has counts as none. */
export function categoryOf(channel: Channel, categories: Category[]): string | null {
  const id = channel.categoryId ?? null;
  return id && categories.some((category) => category.id === id) ? id : null;
}

/** Sorts channels into the sidebar's groups, keeping their order within each. */
export function groupChannels(channels: Channel[], categories: Category[]): ChannelList {
  const byKind = (list: Channel[], kind: ChannelKind) => list.filter((channel) => channel.kind === kind);
  const under = (id: string | null) => channels.filter((channel) => categoryOf(channel, categories) === id);
  const loose = under(null);
  return {
    loose: { text: byKind(loose, "text"), voice: byKind(loose, "voice") },
    categories: [...categories].sort((a, b) => a.position - b.position).map((category) => {
      const inside = under(category.id);
      return { category, text: byKind(inside, "text"), voice: byKind(inside, "voice") };
    }),
  };
}

/** Whether two channels sit in the same group, so one can be moved among the other's neighbours. */
export function sameGroup(a: Channel, b: Channel, categories: Category[]): boolean {
  return a.kind === b.kind && categoryOf(a, categories) === categoryOf(b, categories);
}

/**
 * The full id list after putting `movingId` just before or after `targetId`,
 * for `channel.reorder`. Null when the two are in different groups or nothing
 * would change.
 */
export function reorderedIds(channels: Channel[], categories: Category[], movingId: string, targetId: string, edge: "before" | "after"): string[] | null {
  const moving = channels.find((channel) => channel.id === movingId);
  const target = channels.find((channel) => channel.id === targetId);
  if (!moving || !target || moving === target || !sameGroup(moving, target, categories)) return null;
  const ids = channels.map((channel) => channel.id).filter((id) => id !== movingId);
  const at = ids.indexOf(targetId) + (edge === "after" ? 1 : 0);
  ids.splice(at, 0, movingId);
  // Only the order within the group shows in the sidebar.
  const group = (list: string[]) => list.filter((id) => sameGroup(channels.find((channel) => channel.id === id)!, moving, categories));
  const was = group(channels.map((channel) => channel.id));
  return group(ids).every((id, index) => id === was[index]) ? null : ids;
}

/** A channel's block on screen while dragging: its edges, and the middle of its own row (not of the people under it). */
interface DropRow {
  id: string;
  top: number;
  middle: number;
  bottom: number;
}

/** How far past the first or last row of its group, in pixels, a dragged channel still lands there. */
const DROP_REACH_PX = 18;

/**
 * Where a channel dragged to height `y` lands among the rows of its group (in
 * screen order): above the first row whose middle is below the pointer, else
 * after the last. Gaps between rows and the heading just above count, so the
 * first and last places are as easy to reach as the rest; further away, null.
 */
export function dropSlot(rows: DropRow[], y: number): { id: string; edge: "before" | "after" } | null {
  const last = rows[rows.length - 1];
  if (!last || y < rows[0].top - DROP_REACH_PX || y > last.bottom + DROP_REACH_PX) return null;
  const index = rows.findIndex((row) => y < row.middle);
  if (index === -1) return { id: last.id, edge: "after" };
  // Over the lower part of a block the line goes under it: the same place as above the next.
  const above = rows[index - 1];
  return above && y <= above.bottom ? { id: above.id, edge: "after" } : { id: rows[index].id, edge: "before" };
}

/** The full id list after moving a channel one place up (-1) or down (1) within its group; null at the group's end. */
export function nudgedIds(channels: Channel[], categories: Category[], channelId: string, by: -1 | 1): string[] | null {
  const channel = channels.find((item) => item.id === channelId);
  if (!channel) return null;
  const group = channels.filter((item) => sameGroup(item, channel, categories));
  const neighbour = group[group.indexOf(channel) + by];
  return neighbour ? reorderedIds(channels, categories, channelId, neighbour.id, by < 0 ? "before" : "after") : null;
}

/** Folded categories are remembered per server, in local storage like the notification settings. */
const collapsedKey = (serverId: string) => `invid.voice.collapsed.${serverId}`;

export function loadCollapsed(serverId: string): string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(collapsedKey(serverId)) || "[]");
    return Array.isArray(stored) ? stored.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

export function saveCollapsed(serverId: string, ids: string[]): void {
  localStorage.setItem(collapsedKey(serverId), JSON.stringify(ids));
}
