// What kind of file something is, checked here because once it is encrypted
// nobody else can look. No imports with effects, so it can be unit tested.

import type { MediaItem } from "./types";

/** Types for names Windows leaves the type empty for. */
export const EXTENSION_TYPES: Record<string, string> = {
  png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp",
  mp4: "video/mp4", webm: "video/webm", mp3: "audio/mpeg", ogg: "audio/ogg", opus: "audio/ogg", wav: "audio/wav", m4a: "audio/mp4",
};

/** The kinds of attachment a message can carry. */
export const ATTACHMENT_KINDS = ["image", "video", "audio"] as const;

/** Whether a file's first bytes are what its type says, before it is encrypted and nobody can check. */
export function looksLike(type: string, bytes: Uint8Array): boolean {
  const at = (expected: number[], offset = 0) => expected.every((value, index) => bytes[offset + index] === value);
  const text = (expected: string, offset = 0) => at([...expected].map((char) => char.charCodeAt(0)), offset);
  switch (type) {
    case "image/png": return at([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    case "image/jpeg": return at([0xff, 0xd8, 0xff]);
    case "image/gif": return text("GIF87a") || text("GIF89a");
    case "image/webp": return text("RIFF") && text("WEBP", 8);
    case "video/webm": case "audio/webm": return at([0x1a, 0x45, 0xdf, 0xa3]);
    case "video/mp4": case "audio/mp4": case "audio/x-m4a": return text("ftyp", 4);
    case "audio/mpeg": case "audio/mp3": return text("ID3") || (bytes[0] === 0xff && (bytes[1] & 0xe0) === 0xe0);
    case "audio/ogg": case "video/ogg": return text("OggS");
    case "audio/wav": case "audio/x-wav": case "audio/wave": return text("RIFF") && text("WAVE", 8);
    default: return false;
  }
}

/**
 * A media type safe to give a decrypted blob: the kind it claims, or nothing
 * a page could run. `kind` comes from the server unchecked for old plain
 * messages, so it must be one of the known kinds before it is trusted.
 */
export function blobType(item: Pick<MediaItem, "kind" | "type">): string {
  if (!(ATTACHMENT_KINDS as readonly string[]).includes(item.kind)) return "application/octet-stream";
  return typeof item.type === "string" && /^[a-z]+\/[\w.+-]+$/.test(item.type) && item.type.split("/")[0] === item.kind
    ? item.type
    : "application/octet-stream";
}
