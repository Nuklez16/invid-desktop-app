// Why a channel file did not go up, in the words the Files dialog shows.

import type { FileLimit } from "./types";

/** Bytes an encrypted file has beyond the file itself: AES-GCM's tag. */
export const TAG_BYTES = 16;

/** A size in whole megabytes (MiB), rounded down, as limits are written. */
export const wholeMegabytes = (bytes: number) => Math.floor(bytes / 1048576);

/** What is wrong with a file before it is sent, if anything. Too large is checked before empty. */
export function uploadRefusal(size: number, limit: FileLimit): "too_large" | "empty" | null {
  if (size + TAG_BYTES > limit.maxBytes) return "too_large";
  return size === 0 ? "empty" : null;
}

export interface UploadFailure {
  /** The red line under the name. */
  line: string;
  /** Whether trying the same file again could work. */
  retry: boolean;
}

/**
 * The line for a failed upload, from the error's code and message. A
 * cancelled upload is not a failure and gives null. `size` is the file's size, written out.
 */
export function describeUpload(code: string, message: string, size: string, limit: FileLimit): UploadFailure | null {
  switch (code) {
    case "cancelled": return null;
    case "too_large": return { line: `Too large · the limit is ${wholeMegabytes(limit.maxBytes)} MB · ${size}`, retry: false };
    case "empty": return { line: `Empty file · nothing to upload · ${size}`, retry: false };
    case "unreachable":
    case "disconnected": return { line: `Upload failed · connection lost · ${size}`, retry: true };
    default: return { line: `Upload failed · ${message}`, retry: false };
  }
}
