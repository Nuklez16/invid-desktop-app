// Links in text a server sends, such as a channel's description: which parts
// are web addresses to show as links, and which of those are pictures. Only
// http and https get through, so nothing else (javascript:, data:, file:) is
// ever made clickable or loaded.

export type LinkSegment = { kind: "text"; text: string } | { kind: "link"; text: string; url: string };

interface ParsedLinks {
  /** The text in order, with each address as a link. Joined, the texts give back the input. */
  segments: LinkSegment[];
  /** Addresses of pictures (.png, .jpg, .jpeg, .gif, .webp), in order, each once. */
  images: string[];
}

/** Longer addresses stay plain text. */
export const LINK_MAX = 2048;

const IMAGE_PATH = /\.(png|jpe?g|gif|webp)$/i;

// A candidate starts with http:// or https:// (any case) that doesn't follow a
// letter or digit, and runs to whitespace, a zero-width character, a control
// character, or a character that never belongs in an address as typed.
const CANDIDATE = /(?<![\p{L}\p{N}])https?:\/\/[^\s\u0000-\u001f\u007f-\u009f\u200b-\u200d\u2060\ufeff<>"`{}|\\^]+/giu;

/** Punctuation that ends a sentence rather than the address. */
const TRAILING = /[.,;:!?'"…]$/u;
const CLOSERS: Record<string, string> = { ")": "(", "]": "[" };

/**
 * The address without punctuation that only follows it, e.g. "(see
 * https://a.au/x)." Brackets are counted once: trimming only ever drops
 * closers and punctuation, so the openers' count never changes.
 */
function trimTrailing(candidate: string): string {
  const counts: Record<string, number> = { "(": 0, ")": 0, "[": 0, "]": 0 };
  for (const char of candidate) if (char in counts) counts[char]++;
  let end = candidate.length;
  while (end > 0) {
    const last = candidate[end - 1];
    if (TRAILING.test(last)) {
      end--;
      continue;
    }
    const opener = CLOSERS[last];
    // A closing bracket stays when the address opened one, as in Wikipedia's.
    if (opener && counts[last] > counts[opener]) {
      counts[last]--;
      end--;
      continue;
    }
    break;
  }
  return candidate.slice(0, end);
}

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
const isImageUrl = (url: URL) => IMAGE_PATH.test(url.pathname);

/** Splits `text` into plain text and web links, and lists the links that are pictures. */
export function parseLinks(text: string): ParsedLinks {
  const segments: LinkSegment[] = [];
  const images: string[] = [];
  let last = 0;
  const pushText = (end: number) => {
    if (end > last) segments.push({ kind: "text", text: text.slice(last, end) });
  };
  for (const match of text.matchAll(CANDIDATE)) {
    // Too long to be a link even before trimming: left as text, unexamined.
    if (match[0].length > LINK_MAX) continue;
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
