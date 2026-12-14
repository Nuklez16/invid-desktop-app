// Which words of a message to spell-check, and where they are. Kept apart
// from the checker so it runs under node --test.

/** A word of the text, by UTF-16 offsets, as the field's selection counts them. */
export interface Word {
  start: number;
  end: number;
  text: string;
}

/**
 * Stretches that are not prose: links, e-mail addresses, code, mention
 * tokens (`<@123>`, `<@&role>`), @names and #channels, and :emoji: codes.
 */
const NOT_PROSE = [
  /\b(?:https?:\/\/|www\.)\S+/giu,
  /[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+/gu,
  /`[^`\n]*`?/gu,
  /<[@#][^>\s]*>/gu,
  /(?<![\p{L}\p{N}])[@#][\p{L}\p{N}_.-]+/gu,
  /:[a-z0-9_+-]+:/giu,
];

/** A run of letters, with apostrophes inside it ("don't", "o'clock"). */
const WORD = /\p{L}[\p{L}\p{M}'’]*/gu;

/**
 * The words worth checking. Skipped: anything in NOT_PROSE, single letters,
 * words touching digits or underscores ("mp4", "snake_case"), words with a
 * capital after the first letter (acronyms, CamelCase), and the word the caret
 * is at the end of, which is still being typed.
 */
export function wordsToCheck(text: string, caret: number | null = null): Word[] {
  const skipped: [number, number][] = [];
  for (const pattern of NOT_PROSE) {
    for (const match of text.matchAll(pattern)) skipped.push([match.index, match.index + match[0].length]);
  }
  const inSkipped = (start: number, end: number) => skipped.some(([from, to]) => start < to && end > from);

  const words: Word[] = [];
  for (const match of text.matchAll(WORD)) {
    // Apostrophes at the end are quotes or possessives ("the players'").
    const raw = match[0].replace(/['’]+$/u, "");
    const start = match.index;
    const end = start + raw.length;
    if (raw.length < 2) continue;
    if (/[\p{N}_]/u.test(text[start - 1] ?? "") || /[\p{N}_]/u.test(text[match.index + match[0].length] ?? "")) continue;
    if (/\p{Lu}/u.test(raw.slice(1))) continue;
    if (caret !== null && caret === end) continue;
    if (inSkipped(start, end)) continue;
    words.push({ start, end, text: raw.replace(/’/gu, "'") });
  }
  return words;
}
