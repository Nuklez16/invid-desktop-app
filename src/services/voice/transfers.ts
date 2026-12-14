// Attachments and channel files: encrypted here before they go up, decrypted
// here when they come down, and the decrypted attachments kept as blob: URLs
// while they are on screen.

import { isTauri } from "@tauri-apps/api/core";
import { saveDownload } from "../../app/native";
import type { ServerConnection } from "./connection";
import { b64, decryptFile, encryptFile, utf8 } from "./e2ee";
import { ATTACHMENT_KINDS, blobType, EXTENSION_TYPES, looksLike } from "./fileTypes";
import type { KeyManager } from "./keys";
import type { StateStore } from "./state";
import { TAG_BYTES, uploadRefusal, wholeMegabytes } from "./uploadFailure";
import { VoiceError, type Attachment, type ChannelFile, type FileLimit, type MediaItem, type SealedAttachment } from "./types";

/** Decrypted attachments kept as blob: URLs, beyond those on screen. */
const BLOBS_KEPT = 48;

const notConnected = () => new VoiceError("disconnected", "You are not connected to the server.");
const cancelled = () => new VoiceError("cancelled", "Upload cancelled.");

/** Stops an upload cancelled while it was still being read or encrypted. */
function checkCancelled(signal?: AbortSignal): void {
  if (signal?.aborted) throw cancelled();
}

export interface TransferHost {
  readonly store: StateStore;
  readonly connection: ServerConnection;
  readonly keys: KeyManager;
}

export class Transfers {
  /** Decrypted attachments as blob: URLs, by attachment id, least recently used first. */
  private readonly blobs = new Map<string, { url?: string; promise: Promise<string>; refs: number }>();

  constructor(private readonly host: TransferHost) {}

  private get connected(): boolean {
    return Boolean(this.host.connection.tunnel) && this.host.store.state.phase === "connected";
  }

  /** Where a server emoji is shown from. It carries the session, so it is not for sharing. */
  mediaUrl(kind: "emojis", id: string): string {
    const { tunnel, token } = this.host.connection;
    return `${tunnel?.http ?? ""}/api/${kind}/${encodeURIComponent(id)}?token=${encodeURIComponent(token)}`;
  }

  /**
   * Where a category's custom icon (its `image` path) is shown from, carrying
   * the session like an emoji; null for a path that is not one, so a hostile
   * server can't point the session at another host.
   */
  categoryImageUrl(image: string): string | null {
    if (!/^\/api\/category-icons\/[\w-]+(\?v=\d+)?$/.test(image)) return null;
    const { tunnel, token } = this.host.connection;
    return `${tunnel?.http ?? ""}${image}${image.includes("?") ? "&" : "?"}token=${encodeURIComponent(token)}`;
  }

  /** Fetches something from the server with the session in a header, not the address. */
  private async download(path: string): Promise<Uint8Array<ArrayBuffer>> {
    const { tunnel, token } = this.host.connection;
    if (!tunnel || !token) throw notConnected();
    let response: Response;
    try {
      response = await fetch(`${tunnel.http}${path}`, { headers: { Authorization: `Bearer ${token}` }, credentials: "omit", cache: "no-store" });
    } catch {
      throw new VoiceError("unreachable", "Could not reach the server.");
    }
    if (!response.ok) {
      const data = await response.json().catch(() => undefined);
      throw new VoiceError(data?.error ?? "server_error", data?.message ?? `The server returned an error (${response.status}).`);
    }
    // Read in chunks, each telling the connection the server is there, so a long download sets off no probe.
    const reader = response.body?.getReader();
    if (!reader) return new Uint8Array(await response.arrayBuffer());
    const chunks: Uint8Array[] = [];
    let size = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      this.host.connection.heard();
      chunks.push(value);
      size += value.length;
    }
    const bytes = new Uint8Array(size);
    let at = 0;
    for (const chunk of chunks) {
      bytes.set(chunk, at);
      at += chunk.length;
    }
    return bytes;
  }

  /** Sends bytes to the server with upload progress. */
  private upload<T>(path: string, body: Uint8Array<ArrayBuffer>, headers: Record<string, string>, onProgress: (done: number) => void, signal?: AbortSignal): Promise<T> {
    const { tunnel, token } = this.host.connection;
    if (!tunnel || !this.connected) return Promise.reject(notConnected());
    return new Promise((resolve, reject) => {
      // XMLHttpRequest, for upload progress.
      const upload = new XMLHttpRequest();
      const abort = () => upload.abort();
      const done = () => signal?.removeEventListener("abort", abort);
      upload.open("POST", `${tunnel.http}${path}`);
      upload.responseType = "json";
      upload.setRequestHeader("Authorization", `Bearer ${token}`);
      upload.setRequestHeader("Content-Type", "application/octet-stream");
      for (const [name, value] of Object.entries(headers)) upload.setRequestHeader(name, value);
      upload.upload.onprogress = (event) => {
        // Bytes moving show the server is there, so no probe is sent meanwhile.
        this.host.connection.heard();
        onProgress(event.lengthComputable ? event.loaded / event.total : 0);
      };
      upload.onload = () => {
        done();
        const reply = upload.response as (T & { ok?: boolean; error?: string; message?: string }) | null;
        if (upload.status === 200 && reply?.ok) resolve(reply);
        else reject(new VoiceError(reply?.error ?? "server_error", reply?.message ?? "The server did not take the file."));
      };
      upload.onerror = () => {
        done();
        reject(new VoiceError("unreachable", "The upload was interrupted."));
      };
      upload.onabort = () => {
        done();
        reject(cancelled());
      };
      // Aborting before send() fires no event, so a cancel by now is answered here.
      if (signal?.aborted) return reject(cancelled());
      signal?.addEventListener("abort", abort, { once: true });
      upload.send(body);
    });
  }

  /**
   * A blob: URL of an attachment, decrypted here. Release it when it is off
   * screen; the last few stay decrypted for a while.
   */
  acquireMedia(item: MediaItem): Promise<string> {
    let entry = this.blobs.get(item.id);
    if (entry) {
      // Most recently used goes last.
      this.blobs.delete(item.id);
    } else {
      const made: { url?: string; promise: Promise<string>; refs: number } = { promise: Promise.resolve(""), refs: 0 };
      made.promise = (async () => {
        const bytes = await this.download(`/api/attachments/${encodeURIComponent(item.id)}`);
        const plain = item.key && item.iv ? await decryptFile(bytes, item.key, item.iv) : bytes;
        const url = URL.createObjectURL(new Blob([plain], { type: blobType(item) }));
        if (this.blobs.get(item.id) === made) made.url = url;
        else URL.revokeObjectURL(url);
        return url;
      })();
      made.promise.catch(() => {
        if (this.blobs.get(item.id) === made) this.blobs.delete(item.id);
      });
      entry = made;
    }
    entry.refs += 1;
    this.blobs.set(item.id, entry);
    return entry.promise;
  }

  releaseMedia(id: string): void {
    const entry = this.blobs.get(id);
    if (entry) entry.refs = Math.max(0, entry.refs - 1);
    let extra = this.blobs.size - BLOBS_KEPT;
    for (const [key, item] of this.blobs) {
      if (extra <= 0) break;
      if (item.refs > 0 || !item.url) continue;
      URL.revokeObjectURL(item.url);
      this.blobs.delete(key);
      extra -= 1;
    }
  }

  /** Lets go of every decrypted attachment, once the server is left for good. */
  dropBlobs(): void {
    for (const entry of this.blobs.values()) if (entry.url) URL.revokeObjectURL(entry.url);
    this.blobs.clear();
  }

  /**
   * Encrypts an image, video or sound and uploads it for a message about to
   * be sent. Its key, real name and type go in the sealed message. `onProgress` gets 0 to 1.
   */
  async uploadAttachment(channelId: string, file: File, onProgress: (done: number) => void, signal?: AbortSignal): Promise<SealedAttachment> {
    if (!this.connected) throw notConnected();
    // Windows leaves the type empty for some files.
    const type = file.type || EXTENSION_TYPES[file.name.split(".").pop()?.toLowerCase() ?? ""] || "";
    const kind = type.split("/")[0] as Attachment["kind"];
    if (!(ATTACHMENT_KINDS as readonly string[]).includes(kind)) throw new VoiceError("invalid", `${file.name} is not an image, video or sound.`);
    const limit = this.host.store.state.attachmentLimits[kind];
    if (!limit) throw new VoiceError("files_off", `This server does not take ${kind === "audio" ? "sound" : kind} uploads.`);
    if (file.size + TAG_BYTES > limit) throw new VoiceError("too_large", `${file.name} is too large. ${kind === "audio" ? "Sounds" : kind === "image" ? "Images" : "Videos"} can be up to ${wholeMegabytes(limit)} MB here.`);
    const bytes = new Uint8Array(await file.arrayBuffer());
    checkCancelled(signal);
    // The server can't look inside an encrypted file, so the check is made here.
    if (!looksLike(type, bytes)) throw new VoiceError("invalid", "That file is not the kind it says it is.");
    const { ciphertext, key, iv } = await encryptFile(bytes);
    checkCancelled(signal);
    const query = new URLSearchParams({ channel: channelId, kind });
    const { attachment } = await this.upload<{ attachment: Attachment }>(`/api/attachments?${query}`, ciphertext, {}, onProgress, signal);
    return { id: attachment.id, key: b64(key), iv: b64(iv), name: file.name, type, kind, size: file.size };
  }

  /** A channel's files, newest first, with each one's sealed record opened. */
  async listFiles(channelId: string): Promise<ChannelFile[]> {
    const { store, connection, keys } = this.host;
    const reply = await connection.request<{ files: ChannelFile[]; limit: FileLimit }>("files.list", { channelId });
    const current = store.state.fileLimit;
    if (reply.limit.maxBytes !== current.maxBytes || reply.limit.enabled !== current.enabled) store.set({ fileLimit: reply.limit });
    return Promise.all(reply.files.map(async (file) => ({ ...file, opened: await keys.openFile(channelId, file.uploader.id, file.meta ?? null) })));
  }

  deleteFile(fileId: string): Promise<unknown> {
    return this.host.connection.request("file.delete", { fileId });
  }

  /**
   * Downloads a file, decrypts it here and saves it under its real name. In
   * the app it goes straight into Downloads and this resolves to its path;
   * in a browser the browser's download takes it and this resolves to null.
   */
  async saveFile(file: ChannelFile): Promise<string | null> {
    const opened = file.opened;
    if (file.meta && opened?.status !== "ok") throw new VoiceError("invalid", "This file can't be decrypted yet.");
    const bytes = await this.download(`/api/files/${encodeURIComponent(file.id)}`);
    const plain = opened?.status === "ok" ? await decryptFile(bytes, opened.key, opened.iv) : bytes;
    const name = opened?.status === "ok" ? opened.name : file.name;
    if (isTauri()) return saveDownload(name, new Uint8Array(plain));
    const url = URL.createObjectURL(new Blob([plain], { type: "application/octet-stream" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = name.replace(/[\\/:*?"<>|\u0000-\u001f]/g, "_") || "file";
    link.hidden = true;
    document.body.append(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
    return null;
  }

  /** Encrypts a file and uploads it to a channel, its name and key sealed beside it. `onProgress` is called with 0 to 1. `signal` cancels. */
  async uploadFile(channelId: string, file: File, onProgress: (done: number) => void, signal?: AbortSignal): Promise<ChannelFile> {
    if (!this.connected) throw notConnected();
    const limit = this.host.store.state.fileLimit;
    if (!limit.enabled) throw new VoiceError("files_off", "File transfer is switched off on this server.");
    const refusal = uploadRefusal(file.size, limit);
    if (refusal === "empty") throw new VoiceError("empty", `${file.name} is empty.`);
    if (refusal === "too_large") throw new VoiceError("too_large", `${file.name} is too large. Files can be up to ${wholeMegabytes(limit.maxBytes)} MB on this server.`);
    const plain = new Uint8Array(await file.arrayBuffer());
    checkCancelled(signal);
    const { ciphertext, key, iv } = await encryptFile(plain);
    checkCancelled(signal);
    const meta = await this.host.keys.sealFile(channelId, { name: file.name.slice(0, 255), type: file.type || "application/octet-stream", key: b64(key), iv: b64(iv) });
    checkCancelled(signal);
    const query = new URLSearchParams({ channel: channelId });
    const reply = await this.upload<{ file: ChannelFile }>(`/api/files?${query}`, ciphertext, { "X-Invid-Meta": b64(utf8(JSON.stringify(meta))) }, onProgress, signal);
    return reply.file;
  }
}
