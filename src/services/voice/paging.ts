// The window of a channel's (or thread's) history kept in memory, as Discord
// pages it (community.md section 9 of invid-voice-server): a run of
// consecutive messages, oldest first, with whether there are more before and
// after it. Pages join at either end; the far end is dropped past a cap, so
// a long scroll never holds the whole history.
//
// Nothing here touches the DOM or the connection, so it runs under node's test runner.

/** Messages a page asks for when scrolling. */
export const PAGE_SIZE = 50;
/** Messages asked for around a message (half before it, half from it on); the server's most. */
export const AROUND_SIZE = 100;
/** The most messages a window keeps; past this the far end goes. */
export const WINDOW_MAX = 250;
/** Live messages may grow a window at the present this far past the cap before its oldest go. */
const LIVE_SLACK = PAGE_SIZE;

export interface Paged {
  id: number;
}

/** A run of consecutive messages and whether there are more either side. */
export interface Window<T extends Paged> {
  messages: T[];
  hasBefore: boolean;
  /** True while the window is not at the present: newer messages exist that it does not hold. */
  hasAfter: boolean;
}

/** A `text.history` reply. */
export interface Page<T extends Paged> {
  messages: T[];
  hasBefore: boolean;
  hasAfter: boolean;
}

/** Messages from both, each id once (the later list wins), oldest first. */
export function joinMessages<T extends Paged>(first: T[], second: T[]): T[] {
  const byId = new Map<number, T>();
  for (const message of first) byId.set(message.id, message);
  for (const message of second) byId.set(message.id, message);
  return [...byId.values()].sort((a, b) => a.id - b.id);
}

/** A page that replaces the window: the latest page, or one around a message. */
export function windowOf<T extends Paged>(page: Page<T>): Window<T> {
  return { messages: joinMessages([], page.messages), hasBefore: page.hasBefore, hasAfter: page.hasAfter };
}

/** An older page joins the top; past `max`, the newest go and the window leaves the present. */
export function withOlder<T extends Paged>(window: Window<T>, page: Page<T>, max = WINDOW_MAX): Window<T> {
  const messages = joinMessages(page.messages, window.messages);
  if (messages.length <= max) return { messages, hasBefore: page.hasBefore, hasAfter: window.hasAfter };
  return { messages: messages.slice(0, max), hasBefore: page.hasBefore, hasAfter: true };
}

/** A newer page joins the bottom; past `max`, the oldest go. */
export function withNewer<T extends Paged>(window: Window<T>, page: Page<T>, max = WINDOW_MAX): Window<T> {
  const messages = joinMessages(window.messages, page.messages);
  if (messages.length <= max) return { messages, hasBefore: window.hasBefore, hasAfter: page.hasAfter };
  return { messages: messages.slice(messages.length - max), hasBefore: true, hasAfter: page.hasAfter };
}

/**
 * A message that just arrived live. It joins only a window at the present
 * (one looking at older messages counts it instead); a window grown well past
 * the cap drops its oldest. `added` says whether it went in.
 */
export function withLive<T extends Paged>(window: Window<T>, message: T, max = WINDOW_MAX): { window: Window<T>; added: boolean } {
  if (window.hasAfter) return { window, added: false };
  if (window.messages.some((item) => item.id === message.id)) return { window, added: false };
  const messages = joinMessages(window.messages, [message]);
  if (messages.length <= max + LIVE_SLACK) return { window: { ...window, messages }, added: true };
  return { window: { messages: messages.slice(messages.length - max), hasBefore: true, hasAfter: false }, added: true };
}

/** What to ask for first when a channel opens: around the read marker when it has one, else the latest page. */
export function openingRequest(lastReadId: number): { around?: number; limit: number } {
  return lastReadId > 0 ? { around: lastReadId, limit: AROUND_SIZE } : { limit: PAGE_SIZE };
}

/**
 * Where the "New messages" line goes: before the first message after the
 * read marker not written by this person. Null when there is none in the
 * window (all read, or only their own since).
 */
export function firstUnread<T extends Paged & { author: { id: number } }>(messages: T[], lastReadId: number, me: number | undefined): T | null {
  if (lastReadId <= 0) return null;
  return messages.find((message) => message.id > lastReadId && message.author.id !== me) ?? null;
}

/** How many messages after the read marker the window holds, not counting this person's own. */
export function unreadCount<T extends Paged & { author: { id: number } }>(messages: T[], lastReadId: number, me: number | undefined): number {
  return messages.filter((message) => message.id > lastReadId && message.author.id !== me).length;
}

/** Whether a message is in the window. */
export const holds = <T extends Paged>(window: Window<T>, id: number): boolean => window.messages.some((message) => message.id === id);

/**
 * The message to mark read: the newest in a window at the present, when it is
 * past the marker. Null when there is nothing new to mark or the window is
 * not at the present (what is below it has not been seen).
 */
export function markTarget<T extends Paged>(window: Window<T>, lastReadId: number): number | null {
  if (window.hasAfter) return null;
  const newest = window.messages.at(-1)?.id;
  return newest !== undefined && newest > lastReadId ? newest : null;
}
