const DAY = 86_400_000;
const startOfDay = (date: Date) => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
const clock = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const weekday = new Intl.DateTimeFormat(undefined, { weekday: "short" });
const monthDay = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });
const fullDay = new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" });

function daysAgo(date: Date): number {
  return Math.round((startOfDay(new Date()) - startOfDay(date)) / DAY);
}

/** Compact age for a list row: now, 5m, 1h, Yesterday, Tue, Oct 12. */
export function shortTime(iso: string | null): string {
  if (!iso) return "";
  const date = new Date(iso);
  const minutes = Math.floor((Date.now() - date.getTime()) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  const days = daysAgo(date);
  if (days === 0) return `${Math.floor(minutes / 60)}h`;
  if (days === 1) return "Yesterday";
  return days < 7 ? weekday.format(date) : monthDay.format(date);
}

export function dayLabel(iso: string): string {
  const date = new Date(iso);
  const days = daysAgo(date);
  return days === 0 ? "Today" : days === 1 ? "Yesterday" : fullDay.format(date);
}

export const clockTime = (iso: string) => clock.format(new Date(iso));

export function messageTime(iso: string): string {
  const date = new Date(iso);
  const days = daysAgo(date);
  const time = clock.format(date);
  return days === 0 ? `Today at ${time}` : days === 1 ? `Yesterday at ${time}` : `${monthDay.format(date)}, ${time}`;
}

export function relativeTime(iso: string): string {
  const minutes = Math.floor((Date.now() - new Date(iso).getTime()) / 60_000);
  if (minutes < 1) return "Just now";
  if (minutes < 60) return `${minutes} minute${minutes === 1 ? "" : "s"} ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} hour${hours === 1 ? "" : "s"} ago`;
  return dayLabel(iso) === "Yesterday" ? "Yesterday" : monthDay.format(new Date(iso));
}

/** `relativeTime` inside a sentence ("last just now", "last yesterday"); a date stays as it is. */
export function relativeTimeInline(iso: string): string {
  const when = relativeTime(iso);
  return when === "Just now" || when === "Yesterday" ? when.toLowerCase() : when;
}

export const sameDay = (a: string, b: string) => startOfDay(new Date(a)) === startOfDay(new Date(b));
