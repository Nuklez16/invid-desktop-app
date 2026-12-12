// Searching a server's text (community.md section 10 of invid-voice-server).
// The server can't read sealed messages, so the app pages backwards through
// the history of every channel (and thread) this person can view, opens each
// message here and matches it locally, showing results newest first as they
// come. What it opens stays in memory for the session, never on disk.
//
// The query parsing and matching at the top touch neither the DOM nor the
// connection, so they run under node's test runner.

import { extractMentions, mentionsToText } from "./mentions.ts";
import type { OpenedText, TextMessage, Thread } from "./types.ts";

// The query

/** What `has:` can ask for. */
export type HasKind = "image" | "video" | "sound" | "file" | "link";

export interface SearchQuery {
  /** Words the text must all contain, lowercased. */
  words: string[];
  /** Author names, lowercased, without `@`. */
  from: string[];
  /** Channel or thread names, lowercased, without `#`. */
  in: string[];
  has: HasKind[];
  /** Names mentioned, lowercased, without `@` (also `everyone` and `here`). */
  mentions: string[];
  /** Only messages before the start of that day (ms). */
  before: number | null;
  /** Only messages after the end of that day (ms): from the next day's start. */
  after: number | null;
  pinned: boolean;
  /** What couldn't be understood, in words for people. */
  errors: string[];
}

export const FILTERS = ["from", "in", "has", "mentions", "before", "after", "pinned"] as const;
const HAS: Record<string, HasKind> = { image: "image", images: "image", video: "video", videos: "video", sound: "sound", audio: "sound", file: "file", files: "file", link: "link", links: "link" };
const DAY_MS = 24 * 60 * 60 * 1000;

/** `key:value`, `key:"two words"`, `"a phrase"` or a word. */
const TOKEN = /([a-z]+):(?:"([^"]*)"?|(\S*))|"([^"]*)"?|(\S+)/gi;

/** The start of a day given as `2026-12-01`, `today` or `yesterday` (local time), or null. */
export function parseDay(value: string, now = Date.now()): number | null {
  const today = new Date(now);
  today.setHours(0, 0, 0, 0);
  const word = value.toLowerCase();
  if (word === "today") return today.getTime();
  if (word === "yesterday") return today.getTime() - DAY_MS;
  const ymd = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(value);
  if (!ymd) return null;
  const [year, month, day] = [Number(ymd[1]), Number(ymd[2]), Number(ymd[3])];
  const date = new Date(year, month - 1, day);
  if (date.getFullYear() !== year || date.getMonth() !== month - 1 || date.getDate() !== day) return null;
  return date.getTime();
}

/** Reads a search box's text into words and filters. Unknown `key:value` pairs are searched as words. */
export function parseSearch(input: string, now = Date.now()): SearchQuery {
  const query: SearchQuery = { words: [], from: [], in: [], has: [], mentions: [], before: null, after: null, pinned: false, errors: [] };
  for (const match of input.matchAll(TOKEN)) {
    const key = match[1]?.toLowerCase();
    const value = (match[2] ?? match[3] ?? "").trim();
    if (key && (FILTERS as readonly string[]).includes(key)) {
      if (!value) continue;
      const bare = value.replace(/^[@#]/, "").toLowerCase();
      switch (key) {
        case "from":
          query.from.push(bare);
          break;
        case "in":
          query.in.push(bare);
          break;
        case "mentions":
          query.mentions.push(bare);
          break;
        case "has": {
          const kind = HAS[bare];
          if (kind) query.has.push(kind);
          else query.errors.push(`has: takes image, video, sound, file or link, not "${value}".`);
          break;
        }
        case "before":
        case "after": {
          const day = parseDay(value, now);
          if (day === null) query.errors.push(`${key}: takes a date like 2026-12-01, not "${value}".`);
          else if (key === "before") query.before = day;
          else query.after = day + DAY_MS;
          break;
        }
        case "pinned":
          if (bare === "true" || bare === "yes") query.pinned = true;
          else if (bare !== "false" && bare !== "no") query.errors.push(`pinned: takes true or false, not "${value}".`);
          break;
      }
      continue;
    }
    const text = (match[4] ?? match[0]).trim().toLowerCase();
    if (text) query.words.push(text);
  }
  return query;
}

/** Whether a query asks for anything at all. */
export const queryIsEmpty = (query: SearchQuery): boolean =>
  !query.words.length && !query.from.length && !query.in.length && !query.has.length && !query.mentions.length
  && query.before === null && query.after === null && !query.pinned;

/** A message as search sees it. */
export interface SearchItem {
  /** The opened text; empty when it couldn't be read. */
  body: string;
  readable: boolean;
  authorName: string;
  /** The channel's name, and the thread's when it is in one. */
  channelName: string;
  threadName?: string;
  attachmentKinds: string[];
  createdAt: number;
  pinned: boolean;
  /** The names a `<@id>` or `<@&role>` in the text stands for, lowercased. */
  mentionedNames: string[];
}

const LINK = /\bhttps?:\/\/\S+/i;

/** Whether a message matches every part of the query. */
export function matchesSearch(query: SearchQuery, item: SearchItem): boolean {
  if (queryIsEmpty(query)) return false;
  const body = item.body.toLowerCase();
  if (query.words.length && (!item.readable || !query.words.every((word) => body.includes(word)))) return false;
  if (query.from.length && !query.from.includes(item.authorName.toLowerCase())) return false;
  if (query.in.length) {
    const names = [item.channelName.toLowerCase(), ...(item.threadName ? [item.threadName.toLowerCase()] : [])];
    if (!query.in.some((name) => names.includes(name))) return false;
  }
  for (const kind of query.has) {
    const ok = kind === "link" ? item.readable && LINK.test(item.body)
      : kind === "file" ? item.attachmentKinds.length > 0
        : item.attachmentKinds.includes(kind === "sound" ? "audio" : kind);
    if (!ok) return false;
  }
  if (query.mentions.length && !query.mentions.every((name) => item.mentionedNames.includes(name))) return false;
  if (query.before !== null && item.createdAt >= query.before) return false;
  if (query.after !== null && item.createdAt < query.after) return false;
  if (query.pinned && !item.pinned) return false;
  return true;
}

/** Where the words appear in a text, as sorted, merged [start, end) ranges. */
export function matchRanges(text: string, words: string[]): [number, number][] {
  const lower = text.toLowerCase();
  const ranges: [number, number][] = [];
  for (const word of words) {
    if (!word) continue;
    for (let at = lower.indexOf(word); at !== -1; at = lower.indexOf(word, at + word.length)) ranges.push([at, at + word.length]);
  }
  ranges.sort((a, b) => a[0] - b[0]);
  const merged: [number, number][] = [];
  for (const range of ranges) {
    const last = merged.at(-1);
    if (last && range[0] <= last[1]) last[1] = Math.max(last[1], range[1]);
    else merged.push([range[0], range[1]]);
  }
  return merged;
}

/** A piece of a long text around its first match, with the matches in it. */
export function snippet(text: string, words: string[], width = 160): { text: string; ranges: [number, number][] } {
  const flat = text.replace(/\s+/g, " ").trim();
  const all = matchRanges(flat, words);
  if (flat.length <= width) return { text: flat, ranges: all };
  const first = all[0]?.[0] ?? 0;
  let start = Math.max(0, first - Math.floor(width / 3));
  const end = Math.min(flat.length, start + width);
  start = Math.max(0, end - width);
  const lead = start > 0 ? "…" : "";
  const tail = end < flat.length ? "…" : "";
  const piece = `${lead}${flat.slice(start, end)}${tail}`;
  const shift = lead.length - start;
  const ranges = all
    .filter(([from, to]) => to > start && from < end)
    .map(([from, to]): [number, number] => [Math.max(from, start) + shift, Math.min(to, end) + shift]);
  return { text: piece, ranges };
}

// Running a search

/** One message that matched. */
export interface SearchResult {
  id: number;
  channelId: string;
  /** The channel's name; for a thread, its channel's. */
  channelName: string;
  /** Set for a message in a thread. */
  thread?: { id: string; name: string; parentId: string };
  author: TextMessage["author"];
  createdAt: number;
  pinned: boolean;
  /** The text around the match, and where the words are in it. */
  snippet: { text: string; ranges: [number, number][] };
  readable: boolean;
  attachments: number;
}

export interface SearchStatus {
  /** What was searched for, as typed. */
  query: string;
  running: boolean;
  /** Newest first. */
  results: SearchResult[];
  /** Messages looked at, and channels (and threads) looked in. */
  searched: number;
  channels: number;
  /** Every channel was searched to its start. */
  done: boolean;
  /** Stopped by the person before the end. */
  stopped: boolean;
  /** Why the query can't run, or what failed. */
  error: string;
  /** More matched than are listed. */
  capped: boolean;
}

export const IDLE_SEARCH: SearchStatus = { query: "", running: false, results: [], searched: 0, channels: 0, done: false, stopped: false, error: "", capped: false };

/** The most results listed; the search stops once it has this many. */
export const MAX_RESULTS = 250;
/** Messages asked for per page while searching (the server's most). */
const SEARCH_PAGE = 100;

export interface SearchHost {
  /** The text and voice channels this person can view, with their names. */
  channels(): { id: string; name: string }[];
  /** A channel's threads, open or archived. */
  threads(channelId: string, archived: boolean): Promise<Thread[]>;
  request<T extends Record<string, unknown>>(op: string, data: Record<string, unknown>): Promise<T>;
  /** Fetches the keys of a channel or thread before its messages are opened. */
  sync(channelId: string): Promise<void>;
  /** Opens a message's sealed text. */
  open(message: TextMessage): Promise<OpenedText>;
  /** A person's or role's name, for `<@id>` and `<@&role>`. */
  userName(id: number): string | undefined;
  roleName(id: string): string | undefined;
}

interface Source {
  channelId: string;
  channelName: string;
  thread?: { id: string; name: string; parentId: string };
  /** The oldest message looked at so far: the next page is before it. */
  before?: number;
  oldestAt: number;
  done: boolean;
}

/** Runs searches one at a time and keeps what it opened for the session. */
export class Search {
  status: SearchStatus = IDLE_SEARCH;
  private readonly listeners = new Set<() => void>();
  /** Opened text by message id and IV, so a second search doesn't decrypt again. */
  private opened = new Map<string, OpenedText>();
  private run = 0;
  private readonly host: SearchHost;

  // Written out, not as a parameter property, so Node can run this file's unit tests.
  constructor(host: SearchHost) {
    this.host = host;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  private set(change: Partial<SearchStatus>): void {
    this.status = { ...this.status, ...change };
    for (const listener of this.listeners) listener();
  }

  /** Stops a running search; what it found stays listed. */
  stop(): void {
    if (!this.status.running) return;
    this.run += 1;
    this.set({ running: false, stopped: true });
  }

  /** Forgets every result and all decrypted text: for disconnecting. */
  clear(): void {
    this.run += 1;
    this.opened.clear();
    this.set(IDLE_SEARCH);
  }

  private async openText(message: TextMessage): Promise<OpenedText> {
    if (message.deleted) return { status: "failed" };
    const key = `${message.id}\0${message.sealed?.iv ?? "plain"}`;
    const cached = this.opened.get(key);
    if (cached) return cached;
    const opened = await this.host.open(message);
    // Only final answers are kept: a key that arrives later still opens it next time.
    if (opened.status !== "waiting") this.opened.set(key, opened);
    return opened;
  }

  /** Searches for `input`, replacing any search running. */
  async start(input: string): Promise<void> {
    const run = ++this.run;
    const query = parseSearch(input);
    if (query.errors.length || queryIsEmpty(query)) {
      this.set({ ...IDLE_SEARCH, query: input, error: query.errors[0] ?? "Type something to search for, or a filter such as from:name." });
      return;
    }
    this.set({ ...IDLE_SEARCH, query: input, running: true });
    const live = () => run === this.run;
    try {
      const sources = await this.sources(query);
      if (!live()) return;
      const results: SearchResult[] = [];
      let searched = 0;
      const visited = new Set<string>();
      for (;;) {
        // The source least far back goes next, so results come roughly newest first.
        const next = sources.filter((source) => !source.done).sort((a, b) => b.oldestAt - a.oldestAt)[0];
        if (!next) break;
        if (!visited.has(next.channelId)) {
          visited.add(next.channelId);
          await this.host.sync(next.channelId).catch(() => undefined);
          if (!live()) return;
        }
        const reply = await this.host.request<{ messages: TextMessage[]; hasBefore?: boolean; hasMore?: boolean }>("text.history", {
          channelId: next.channelId, limit: SEARCH_PAGE, ...(next.before ? { before: next.before } : {}),
        });
        if (!live()) return;
        const page = reply.messages ?? [];
        for (const message of page) {
          if (message.deleted) continue;
          const opened = await this.openText(message);
          if (!live()) return;
          const item = this.itemOf(message, opened, next);
          if (matchesSearch(query, item)) results.push(this.resultOf(message, item, next, query));
        }
        searched += page.length;
        next.before = page[0]?.id ?? next.before;
        next.oldestAt = page[0]?.createdAt ?? 0;
        next.done = !(reply.hasBefore ?? reply.hasMore) || page.length === 0 || (query.after !== null && next.oldestAt < query.after);
        results.sort((a, b) => b.createdAt - a.createdAt || b.id - a.id);
        const capped = results.length > MAX_RESULTS;
        this.set({ results: results.slice(0, MAX_RESULTS), searched, channels: visited.size, capped });
        if (capped) break;
      }
      this.set({ running: false, done: !this.status.capped });
    } catch (failure) {
      if (live()) this.set({ running: false, error: failure instanceof Error ? failure.message : "The search failed." });
    }
  }

  /** The channels, and their threads, a query looks in. */
  private async sources(query: SearchQuery): Promise<Source[]> {
    const sources: Source[] = [];
    const wanted = (...names: string[]) => !query.in.length || names.some((name) => query.in.includes(name.toLowerCase()));
    for (const channel of this.host.channels()) {
      if (wanted(channel.name)) sources.push({ channelId: channel.id, channelName: channel.name, oldestAt: Infinity, done: false });
      const threads = [
        ...(await this.host.threads(channel.id, false).catch(() => [] as Thread[])),
        ...(await this.host.threads(channel.id, true).catch(() => [] as Thread[])),
      ];
      for (const thread of threads) {
        if (!wanted(channel.name, thread.name)) continue;
        sources.push({ channelId: thread.id, channelName: channel.name, thread: { id: thread.id, name: thread.name, parentId: channel.id }, oldestAt: Infinity, done: false });
      }
    }
    return sources;
  }

  private itemOf(message: TextMessage, opened: OpenedText, source: Source): SearchItem {
    const readable = opened.status === "ok" || opened.status === "plain";
    const raw = opened.status === "ok" ? opened.body : opened.status === "plain" ? message.body : "";
    const known = (name: string | undefined) => (name ? { name } : undefined);
    // Mentions read as names, as the chat shows them, for matching and the snippet.
    const body = mentionsToText(raw, { user: (id) => known(this.host.userName(id)), role: (id) => known(this.host.roleName(id)) });
    const kinds = opened.status === "ok"
      ? opened.attachments.map((item) => item.kind)
      : opened.status === "plain" ? message.attachments.map((item) => item.kind) : [];
    const said = extractMentions(raw);
    const mentionedNames = [
      ...said.users.map((id) => this.host.userName(id)?.toLowerCase()).filter((name): name is string => Boolean(name)),
      ...said.roles.map((id) => this.host.roleName(id)?.toLowerCase()).filter((name): name is string => Boolean(name)),
      ...(said.everyone ? ["everyone"] : []),
      ...(said.here ? ["here"] : []),
    ];
    return {
      body,
      readable,
      authorName: message.author.username,
      channelName: source.channelName,
      threadName: source.thread?.name,
      attachmentKinds: kinds,
      createdAt: message.createdAt,
      pinned: Boolean(message.pinnedAt),
      mentionedNames,
    };
  }

  private resultOf(message: TextMessage, item: SearchItem, source: Source, query: SearchQuery): SearchResult {
    return {
      id: message.id,
      channelId: message.channelId,
      channelName: source.channelName,
      thread: source.thread,
      author: message.author,
      createdAt: message.createdAt,
      pinned: item.pinned,
      snippet: snippet(item.body, query.words),
      readable: item.readable,
      attachments: item.attachmentKinds.length,
    };
  }
}
