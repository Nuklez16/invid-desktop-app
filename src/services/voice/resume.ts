// Where to connect when the app opens: back to the server (and voice
// channel) the person was in when the app last closed, or else the saved
// server they chose to connect to on startup. Kept in local storage beside
// the saved servers (bookmarks.ts).

import type { Bookmark } from "./bookmarks.ts";

// As bookmarks.ts compares them; not imported, so this file loads in node --test.
const sameAddress = (a: { host: string; port: number }, b: { host: string; port: number }) =>
  a.host.toLowerCase() === b.host.toLowerCase() && a.port === b.port;

/** The server, and voice channel if any, the person was in when the app closed. */
export interface ResumePoint {
  host: string;
  port: number;
  /** The voice channel they were in, by id and by name for messages; null when in none. */
  channelId: string | null;
  channelName: string | null;
}

/** What to do on startup: connect to `bookmark`, then join `channelId` when it is set. */
export interface StartupTarget {
  bookmark: Bookmark;
  channelId: string | null;
  channelName: string | null;
}

const KEY = "invid.voice.resume";

export function loadResume(): ResumePoint | null {
  try {
    const stored = JSON.parse(localStorage.getItem(KEY) || "null") as Partial<ResumePoint> | null;
    if (typeof stored?.host !== "string" || !Number.isInteger(stored.port)) return null;
    const channelId = typeof stored.channelId === "string" ? stored.channelId : null;
    return { host: stored.host, port: stored.port!, channelId, channelName: channelId && typeof stored.channelName === "string" ? stored.channelName : null };
  } catch {
    return null;
  }
}

/** Remembers where the person is, or forgets it (null) once they disconnect on purpose. */
export function saveResume(point: ResumePoint | null): void {
  try {
    if (point) localStorage.setItem(KEY, JSON.stringify(point));
    else localStorage.removeItem(KEY);
  } catch {
    // Storage full or refused: the next launch simply doesn't reconnect.
  }
}

/**
 * Where to connect on startup. The place the app closed in comes first, as
 * long as that server is still saved (its saved copy holds the certificate
 * the person trusted); else the saved server marked to connect on startup.
 */
export function startupTarget(resume: ResumePoint | null, saved: Bookmark[]): StartupTarget | null {
  const back = resume && saved.find((bookmark) => sameAddress(bookmark, resume));
  if (back) return { bookmark: back, channelId: resume.channelId, channelName: resume.channelName };
  const chosen = saved.find((bookmark) => bookmark.startup);
  return chosen ? { bookmark: chosen, channelId: null, channelName: null } : null;
}
