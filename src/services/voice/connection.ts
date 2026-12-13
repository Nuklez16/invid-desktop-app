// The connection to one voice server: the tunnel, the HTTP steps that get a
// session (docs/protocol.md in the voice server), the WebSocket with its
// requests and replies, and the timing of reconnects.
//
// Every connect or reconnect is an attempt with a generation. Closing the
// connection (disconnect, cancel, a new connect) ends every attempt before it,
// so a slow attempt that finishes afterwards closes what it opened and stops,
// rather than bringing back a connection nobody wants or tearing down a newer one.

import type { Session } from "../api/auth";
import { ApiError } from "../api/client";
import { addressOf, findBookmark, loadBookmarks, sameAddress, type Bookmark } from "./bookmarks";
import { openTunnel, type Tunnel } from "./tunnel";
import { PasswordNeeded, PROTOCOL, TrustNeeded, VoiceError, type ServerInfo } from "./types";

export const REQUEST_TIMEOUT_MS = 10_000;
/** Waits between reconnect attempts; the last repeats. */
export const RETRY_MS = [2_000, 5_000, 10_000, 30_000];

export type Frame = Record<string, unknown>;

/** Thrown by an attempt that was overtaken: by a disconnect, cancel or a newer connect. */
export const cancelled = () => new VoiceError("cancelled", "The connection was cancelled.");

export async function call<T>(url: string, body?: object): Promise<T> {
  let response: Response;
  try {
    response = await fetch(url, {
      method: body ? "POST" : "GET",
      headers: body ? { "Content-Type": "application/json" } : undefined,
      body: body ? JSON.stringify(body) : undefined,
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      credentials: "omit",
    });
  } catch {
    throw new VoiceError("unreachable", "Could not reach that server.");
  }
  const data = await response.json().catch(() => undefined);
  if (!response.ok || !data) {
    throw new VoiceError(data?.error ?? "server_error", data?.message ?? `The server returned an error (${response.status}).`);
  }
  return data as T;
}

/** Codes of failures that may go away by trying again. */
const PASSING = new Set(["unreachable", "server_error", "full", "slow_down", "timeout", "disconnected", "voice_offline"]);

/**
 * Whether a reconnect that failed this way is worth trying again. A changed
 * certificate or password, or a refusal, will not change by asking again, and
 * a changed certificate must be shown to the person rather than retried.
 */
export function retryable(failure: unknown): boolean {
  if (failure instanceof TrustNeeded || failure instanceof PasswordNeeded) return false;
  if (failure instanceof ApiError) return failure.status === 0 || failure.status === 429 || failure.status >= 500;
  if (failure instanceof VoiceError) return PASSING.has(failure.code);
  return false;
}

/** What the person is told when reconnecting stops for good. */
export function givenUp(failure: unknown): string {
  if (failure instanceof TrustNeeded) {
    return failure.changed
      ? "This server's certificate changed since you last connected. Connect again to check it before trusting it."
      : "This server's certificate needs your approval. Connect again to check it.";
  }
  if (failure instanceof PasswordNeeded) return "This server's password changed. Connect again to enter it.";
  return failure instanceof Error && failure.message ? failure.message : "The connection to the server was lost.";
}

/** One connect or reconnect. `live` turns false once it has been overtaken. */
export interface Attempt {
  readonly live: boolean;
  /** Throws `cancelled` once overtaken; call after every wait. */
  check(): void;
}

/** What a server says when a connection is made. */
export interface Dialed {
  hello: Frame;
  info: ServerInfo;
  tunnel: Tunnel;
}

export interface ConnectionEvents {
  /** An event from the server (anything that is not a reply). */
  event(frame: Frame): void;
  /** The live connection closed without being asked to. */
  lost(): void;
}

export class ServerConnection {
  tunnel?: Tunnel;
  /** The session with this server, for file transfers. */
  token = "";
  private socket?: WebSocket;
  private readonly pending = new Map<number, { resolve: (value: Frame) => void; reject: (error: Error) => void; timer: number }>();
  private nextId = 1;
  private generation = 0;
  private retryTimer?: number;
  private retries = 0;

  constructor(private readonly events: ConnectionEvents) {}

  /** Starts an attempt, ending every one before it. */
  begin(): Attempt {
    const generation = ++this.generation;
    const owner = this;
    return {
      get live() {
        return generation === owner.generation;
      },
      check() {
        if (generation !== owner.generation) throw cancelled();
      },
    };
  }

  get open(): boolean {
    return this.socket?.readyState === WebSocket.OPEN;
  }

  /**
   * Reaches the server, checks who it is, gets a session and opens the live
   * connection, resolving with its `hello`. Once `hello` arrives the
   * connection is this one's: requests go out on it and events come in.
   */
  async dial(attempt: Attempt, session: Session, bookmark: Bookmark, password?: string): Promise<Dialed> {
    const tunnel = await openTunnel(bookmark.host, bookmark.port, bookmark.pin);
    let socket: WebSocket | undefined;
    try {
      attempt.check();
      const info = await call<ServerInfo>(`${tunnel.http}/api/info`);
      attempt.check();
      if (info.protocol !== PROTOCOL) {
        throw new VoiceError("protocol", info.protocol > PROTOCOL
          ? "This server needs a newer version of Invid Desktop."
          : "This server runs an older version that this app can no longer connect to.");
      }
      if (info.passwordRequired && !password) throw new PasswordNeeded(false);
      // A voice pass works only on the server it names. A server claiming the id
      // of another saved server, or changing its own, could be trying to get a
      // pass it can replay there, so it gets none. The saved id is looked up
      // here, whatever the screen that asked to connect passed.
      const expected = findBookmark(bookmark)?.serverId ?? bookmark.serverId;
      if (expected && expected !== info.serverId) {
        throw new VoiceError("identity", "This server's identity changed since you last connected. Remove it and add it again only if its owner says they rebuilt it.");
      }
      const claimed = loadBookmarks().find((other) => other.serverId === info.serverId && !sameAddress(other, bookmark));
      if (claimed) {
        throw new VoiceError("identity", `This server claims to be ${claimed.name} (${addressOf(claimed)}). It was not contacted further.`);
      }

      const { pass } = await session.request<{ pass: string }>("/voice/pass", { body: { serverId: info.serverId } });
      attempt.check();
      let token: string;
      try {
        ({ token } = await call<{ token: string }>(`${tunnel.http}/api/session`, { pass, password }));
      } catch (failure) {
        if (failure instanceof VoiceError && (failure.code === "wrong_password" || failure.code === "password_required")) {
          throw new PasswordNeeded(failure.code === "wrong_password");
        }
        throw failure;
      }
      attempt.check();
      const opened = await this.openSocket(`${tunnel.ws}/api/ws?token=${encodeURIComponent(token)}`);
      socket = opened.socket;
      attempt.check();
      this.tunnel = tunnel;
      this.socket = socket;
      this.token = token;
      return { hello: opened.hello, info, tunnel };
    } catch (failure) {
      if (socket) {
        socket.onclose = null;
        socket.close();
      }
      tunnel.close();
      throw failure;
    }
  }

  /** Opens the WebSocket and resolves with it and the server's `hello`. */
  private openSocket(url: string): Promise<{ socket: WebSocket; hello: Frame }> {
    return new Promise((resolve, reject) => {
      const socket = new WebSocket(url);
      let greeted = false;
      const timer = window.setTimeout(() => {
        if (!greeted) socket.close();
      }, REQUEST_TIMEOUT_MS);
      socket.onmessage = (event) => {
        let frame: Frame;
        try {
          frame = JSON.parse(String(event.data)) as Frame;
        } catch {
          return;
        }
        if (!greeted && frame.event === "hello") {
          greeted = true;
          clearTimeout(timer);
          resolve({ socket, hello: frame });
        } else if (greeted && this.socket === socket) {
          this.receive(frame);
        }
      };
      socket.onclose = () => {
        clearTimeout(timer);
        if (!greeted) reject(new VoiceError("unreachable", "The server closed the connection."));
        else if (this.socket === socket) this.events.lost();
      };
    });
  }

  request<T extends Frame = Frame>(op: string, data: Frame = {}): Promise<T> {
    const socket = this.socket;
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      return Promise.reject(new VoiceError("disconnected", "You are not connected to the server."));
    }
    const id = this.nextId++;
    return new Promise<T>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        this.pending.delete(id);
        reject(new VoiceError("timeout", "The server did not answer in time."));
      }, REQUEST_TIMEOUT_MS);
      this.pending.set(id, { resolve: resolve as (value: Frame) => void, reject, timer });
      // The envelope goes last, so no field of `data` can stand in for the request id.
      socket.send(JSON.stringify({ ...data, id, op }));
    });
  }

  private receive(frame: Frame): void {
    if (typeof frame.re !== "number") {
      this.events.event(frame);
      return;
    }
    const waiting = this.pending.get(frame.re);
    if (!waiting) return;
    this.pending.delete(frame.re);
    clearTimeout(waiting.timer);
    if (frame.ok) waiting.resolve(frame);
    else waiting.reject(new VoiceError(String(frame.error ?? "server_error"), String(frame.message ?? "The server refused that."), frame));
  }

  /**
   * Closes the connection and ends every attempt in progress, including a
   * reconnect that is waiting to run.
   */
  close(): void {
    this.generation += 1;
    clearTimeout(this.retryTimer);
    this.retryTimer = undefined;
    const socket = this.socket;
    this.socket = undefined;
    socket?.close();
    for (const { reject, timer } of this.pending.values()) {
      clearTimeout(timer);
      reject(new VoiceError("disconnected", "The connection to the server was lost."));
    }
    this.pending.clear();
    this.token = "";
    this.tunnel?.close();
    this.tunnel = undefined;
  }

  /** Runs `work` after the next wait in the reconnect backoff. */
  retryLater(work: () => void): void {
    clearTimeout(this.retryTimer);
    const delay = RETRY_MS[Math.min(this.retries, RETRY_MS.length - 1)];
    this.retries += 1;
    this.retryTimer = window.setTimeout(() => {
      this.retryTimer = undefined;
      work();
    }, delay);
  }

  /** A connection was made: the next loss starts the backoff from the beginning. */
  connected(): void {
    this.retries = 0;
  }

  /** Forgets the backoff, for a connection the person starts. */
  resetRetries(): void {
    this.retries = 0;
  }
}
