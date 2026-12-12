import { toastError } from "../../components/toast";
import { addressOf, type Bookmark } from "../../services/voice/bookmarks";

/** A server's place on the network. */
export type Address = { host: string; port: number };

export const sameAddress = (a: Address | undefined | null, b: Address | undefined | null) =>
  Boolean(a && b) && a!.host.toLowerCase() === b!.host.toLowerCase() && a!.port === b!.port;

/** Runs `work`, showing `title` with the reason if it fails. */
export const act = (title: string, work: Promise<unknown>) => void work.catch((failure) => toastError(title, failure));

/** The drag type for a person being moved between channels. */
export const MEMBER_DRAG = "application/x-invid-voice-member";

/** A voice server's time, a number of milliseconds, as the ISO text the date helpers take. */
export const iso = (at: number) => new Date(at).toISOString();

/** A saved server's name, or its address when it has none yet. */
export const serverName = (server: Bookmark) => server.name || addressOf(server);

/** Two letters to stand for a server: the initials of its name, or the start of its address. */
export function serverInitials(name: string): string {
  const words = name.split(/[^A-Za-z0-9]+/).filter(Boolean);
  const letters = words.length > 1 && !/^\d/.test(words[0]) ? words[0][0] + words[1][0] : (words[0] ?? "?").slice(0, 2);
  return letters.toUpperCase();
}

/** A size in bytes for people: "512 B", "8.3 KB", "120 MB". */
export function formatBytes(count: number): string {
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

/** A length of time: "45s", "3m 05s", "2h 03m 05s". */
export function duration(milliseconds: number): string {
  const total = Math.max(0, Math.floor(milliseconds / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  if (hours) return `${hours}h ${String(minutes).padStart(2, "0")}m ${String(seconds).padStart(2, "0")}s`;
  return minutes ? `${minutes}m ${String(seconds).padStart(2, "0")}s` : `${seconds}s`;
}

export const percent = (value: number) => `${value < 10 ? value.toFixed(1) : Math.round(value)}%`;
