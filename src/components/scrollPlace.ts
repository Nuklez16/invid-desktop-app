// Where a message list was left, so switching between direct messages and a
// voice server (which unmounts the list) comes back to the same place: the
// newest message if the reader was there, else the message they were reading.
// Held in memory for the session only.

/** A list's place: at the bottom, or `id` sitting `top` px below the list's top edge. */
export interface ScrollPlace {
  pinned: boolean;
  id: number | null;
  top: number;
  /** The last load anchor the list followed (voice channels), so it isn't followed again. */
  seq?: number;
}

const places = new Map<string, ScrollPlace>();

export const scrollPlaces = {
  get: (key: string): ScrollPlace | undefined => places.get(key),
  set: (key: string, place: ScrollPlace): void => void places.set(key, place),
};

/** The first `[data-message]` row still showing at the top of `list`, and where it sits. */
export function topOnScreen(list: HTMLElement | null): { id: number; top: number } | null {
  if (!list) return null;
  const box = list.getBoundingClientRect();
  for (const line of list.querySelectorAll<HTMLElement>("[data-message]")) {
    const rect = line.getBoundingClientRect();
    if (rect.bottom > box.top) return { id: Number(line.dataset.message), top: rect.top - box.top };
  }
  return null;
}

/** Scrolls `list` so the row `id` sits `top` px below its top edge. False when the row isn't there. */
export function restorePlace(list: HTMLElement, id: number, top: number): boolean {
  const row = list.querySelector<HTMLElement>(`[data-message="${id}"]`);
  if (!row) return false;
  list.scrollTop += row.getBoundingClientRect().top - list.getBoundingClientRect().top - top;
  return true;
}
