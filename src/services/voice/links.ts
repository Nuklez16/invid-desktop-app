// Links in text a server sends, such as a channel's description: which parts
// are web addresses to show as links, and which of those are pictures. Only
// http and https get through, so nothing else (javascript:, data:, file:) is
// ever made clickable or loaded.

export type LinkSegment = { kind: "text"; text: string } | { kind: "link"; text: string; url: string };

export interface ParsedLinks {
  /** The text in order, with each address as a link. Joined, the texts give back the input. */
  segments: LinkSegment[];
  /** Addresses of pictures (.png, .jpg, .jpeg, .gif, .webp), in order, each once. */
  images: string[];
}

/** Longer addresses stay plain text. */
export const LINK_MAX = 2048;

const IMAGE_PATH = /\.(png|jpe?g|gif|webp)$/i;

// A candidate starts with http:// or https:// (any case) that doesn't follow a
// letter or digit, and runs to whitespace, a zero-width space, a control
// character, or a character that never belongs in an address as typed.
const CANDIDATE = /(?<![\p{L}\p{N}])https?:\/\/[^\s\u0000-\u001f\u007f-\u009f​-‍⁠﻿<>"`{}|\\^]+/giu;

/** Punctuation that ends a sentence rather than the address. */
const TRAILING = /[.,;:!?'"…]$/u;
const CLOSERS: Record<string, string> = { ")": "(", "]": "[" };

/** The address without punctuation that only follows it, e.g. "(see https://a.au/x)." */
function trimTrailing(candidate: string): string {
  let text = candidate;
  for (;;) {
    const last = text.at(-1)!;
    if (TRAILING.test(last)) {
      text = text.slice(0, -1);
      continue;
    }
    const opener = CLOSERS[last];
    // A closing bracket stays when the address opened one, as in Wikipedia's.
    if (opener && count(text, last) > count(text, opener)) {
      text = text.slice(0, -1);
      continue;
    }
    return text;
  }
}

const count = (text: string, char: string) => text.split(char).length - 1;

/** The address to open for `candidate`, or null when it isn't a safe web address. */
export function safeUrl(candidate: string): URL | null {
  if (candidate.length > LINK_MAX) return null;
  let url: URL;
  try {
    url = new URL(candidate);
  } catch {
    return null;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return null;
  if (!url.hostname || url.username || url.password) return null;
  if (url.href.length > LINK_MAX) return null;
  return url;
}

/** Whether `url` (already safe) points at a picture by its file name. */
export const isImageUrl = (url: URL) => IMAGE_PATH.test(url.pathname);

/** Splits `text` into plain text and web links, and lists the links that are pictures. */
export function parseLinks(text: string): ParsedLinks {
  const segments: LinkSegment[] = [];
  const images: string[] = [];
  let last = 0;
  const pushText = (end: number) => {
    if (end > last) segments.push({ kind: "text", text: text.slice(last, end) });
  };
  for (const match of text.matchAll(CANDIDATE)) {
    const candidate = trimTrailing(match[0]);
    const url = safeUrl(candidate);
    if (!url) continue;
    pushText(match.index!);
    segments.push({ kind: "link", text: candidate, url: url.href });
    if (isImageUrl(url) && !images.includes(url.href)) images.push(url.href);
    last = match.index! + candidate.length;
  }
  pushText(text.length);
  return { segments, images };
}
