// The connection to one voice server: the tunnel, the HTTP steps that get a
// session (docs/protocol.md in the voice server), the QUIC streams with their
// requests and replies, and noticing when the server has gone quiet.
// Reconnecting is timed by reconnect.ts and run by client.ts.
//
// Every connect or reconnect is an attempt with a generation. Closing the
// connection (disconnect, cancel, a new connect) ends every attempt before it,
// so a slow attempt that finishes afterwards closes what it opened and stops,
// rather than bringing back a connection nobody wants or tearing down a newer one.

import { identityChange, openFailure } from "./openFailure";
import { NativeConnection } from "./nativeConnection";
import type { Session } from "../api/auth";
import { ApiError } from "../api/client";
import { addressOf, findBookmark, loadBookmarks, sameAddress, type Bookmark } from "./bookmarks";
import { openTunnel, type Tunnel } from "./tunnel";
import { PasswordNeeded, PROTOCOL, TrustNeeded, VoiceError, type ServerInfo } from "./types";

export const REQUEST_TIMEOUT_MS = 10_000;
/**
 * How long the server may say nothing before it is asked whether it is still
 * there. A connection whose network went away stays open, with nothing coming
 * through, until TCP gives up, which can take many minutes, and in the app
 * the loopback tunnel keeps the page's side open for as long. So a probe
 * that goes unanswered for PROBE_TIMEOUT_MS counts as the connection lost.
 * Bytes moving through an upload or download count as hearing from it (`heard`).
 */
export const PROBE_AFTER_MS = 10_000;
/** How long the probe waits for its reply; longer than a request, as a busy link may be slow to answer. */
export const PROBE_TIMEOUT_MS = 20_000;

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
const PASSING = new Set(["unreachable", "udp_unreachable", "server_error", "full", "slow_down", "timeout", "disconnected", "voice_offline"]);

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
  private socket?: NativeConnection;
  private readonly pending = new Map<number, { resolve: (value: Frame) => void; reject: (error: Error) => void; timer: number }>();
  private nextId = 1;
  private generation = 0;
  /** When anything last came from the server (performance.now()), and the check that asks when it has been quiet. */
  private heardAt = 0;
  private watchdog?: number;
  private probing = false;
  /** This person's id on the server, for the request that checks the server is there. */
  private selfId = 0;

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

  get native(): NativeConnection | undefined {
    return this.socket;
  }

  get open(): boolean {
    return this.socket?.open === true;
  }

  /**
   * Reaches the server, checks who it is, gets a session and opens the live
   * connection, resolving with its `hello`. Once `hello` arrives the
   * connection is this one's: requests go out on it and events come in.
   */
  async dial(attempt: Attempt, session: Session, bookmark: Bookmark, password: string | undefined, nativeDevice: () => Promise<string>): Promise<Dialed> {
    const tunnel = await openTunnel(bookmark.host, bookmark.port, bookmark.pin);
    let socket: NativeConnection | undefined;
    try {
      attempt.check();
      const info = await call<ServerInfo>(`${tunnel.http}/api/info`);
      attempt.check();
      const protocol = PROTOCOL;
      if (info.protocol !== protocol) {
        throw new VoiceError("protocol", info.protocol > protocol
          ? "This server needs a newer version of Invid Desktop."
          : "This server runs an older version that this app can no longer connect to.");
      }
      if (info.passwordRequired && !password) throw new PasswordNeeded(false);
      // A voice pass works only on the server it names. A server claiming the id
      // of another saved server, or changing its own, could be trying to get a
      // pass it can replay there, so it gets none. The saved id is looked up
      // here, whatever the screen that asked to connect passed.
      // The one exception is a server the person has just trusted again after
      // its certificate changed: rebuilt, it has a new id as well. An id that
      // another saved server holds is still refused below.
      if (identityChange(findBookmark(bookmark), bookmark, info.serverId) === "refused") {
        throw new VoiceError("identity", "This server's identity changed since you last connected. Remove it from your saved servers and add it again only if its owner says they rebuilt it.");
      }
      const claimed = loadBookmarks().find((other) => other.serverId === info.serverId && !sameAddress(other, bookmark));
      if (claimed) {
        throw new VoiceError("identity", `This server claims to be ${claimed.name} (${addressOf(claimed)}). It was not contacted further.`);
      }

      const { pass } = await session.request<{ pass: string }>("/voice/pass", { body: { serverId: info.serverId } });
      attempt.check();
      let token: string;
      let ticket: string;
      const deviceId = await nativeDevice();
      attempt.check();
      if (!deviceId) throw new VoiceError("protocol", "Native voice needs a registered device.");
      try {
        const grant = await call<{ token: string; ticket?: string; protocol?: number }>(
          `${tunnel.http}/api/session`, { pass, password, protocol, deviceId },
        );
        token = grant.token;
        if (grant.protocol !== protocol || !grant.ticket) throw new VoiceError("protocol", "The server did not issue a native ticket.");
        ticket = grant.ticket;
      } catch (failure) {
        if (failure instanceof VoiceError && (failure.code === "wrong_password" || failure.code === "password_required")) {
          throw new PasswordNeeded(failure.code === "wrong_password");
        }
        throw failure;
      }
      attempt.check();
      const opened = await this.openSocket(new NativeConnection(tunnel, ticket), bookmark.port);
      socket = opened.socket;
      attempt.check();
      if (opened.hello.protocol !== protocol || (opened.hello.me as { id?: number })?.id !== session.user.id) {
        throw new VoiceError("identity", "The server returned an unexpected native session.");
      }
      this.tunnel = tunnel;
      this.socket = socket;
      this.token = token;
      this.selfId = Number((opened.hello.me as { id?: unknown } | undefined)?.id) || 0;
      this.watch(socket);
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

  /** Waits for the server’s `hello`. */
  private openSocket(socket: NativeConnection, serverPort: number): Promise<{ socket: NativeConnection; hello: Frame }> {
    return new Promise((resolve, reject) => {
      let greeted = false;
      const timer = window.setTimeout(() => {
        if (!greeted) socket.close();
      }, REQUEST_TIMEOUT_MS);
      socket.onmessage = (event: MessageEvent) => {
        let frame: Frame;
        try {
          frame = JSON.parse(String(event.data)) as Frame;
        } catch {
          return;
        }
        if (!String(frame.event).startsWith("native.")) this.heardAt = performance.now();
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
        if (!greeted) reject(openFailure(socket.closeReason, serverPort));
        else if (this.socket === socket) this.events.lost();
      };
    });
  }

  /** Something came from the server outside the socket (an upload or download moving): no need to ask whether it is there. */
  heard(): void {
    this.heardAt = performance.now();
  }

  request<T extends Frame = Frame>(op: string, data: Frame = {}, timeout = REQUEST_TIMEOUT_MS): Promise<T> {
    const socket = this.socket;
    if (!socket?.open) {
      return Promise.reject(new VoiceError("disconnected", "You are not connected to the server."));
    }
    const id = this.nextId++;
    return new Promise<T>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        this.pending.delete(id);
        reject(new VoiceError("timeout", "The server did not answer in time."));
      }, timeout);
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
   * Every few seconds, while the connection is quiet, asks the server
   * something small. A reply of any kind, any other frame, or an upload or
   * download moving shows it is there; no reply within PROBE_TIMEOUT_MS means
   * the connection is lost, though the socket
   * still looks open. `member.info` about oneself changes nothing on the
   * server and does not count as activity there.
   */
  private watch(socket: NativeConnection): void {
    clearInterval(this.watchdog);
    this.heardAt = performance.now();
    this.probing = false;
    this.watchdog = window.setInterval(() => {
      if (this.socket !== socket || this.probing || performance.now() - this.heardAt < PROBE_AFTER_MS) return;
      this.probing = true;
      this.request("member.info", { userId: this.selfId }, PROBE_TIMEOUT_MS).catch((failure) => {
        if (failure instanceof VoiceError && failure.code === "timeout") this.drop(socket);
      }).finally(() => {
        this.probing = false;
      });
    }, PROBE_AFTER_MS / 2);
  }

  /**
   * Gives up on a socket that stopped answering. Closing it would wait for a
   * closing handshake the server cannot answer, so it is let go of and the
   * loss reported now.
   */
  private drop(socket: NativeConnection): void {
    if (this.socket !== socket) return;
    socket.onclose = null;
    socket.onmessage = null;
    this.events.lost();
  }

  /** Closes the connection and ends every attempt in progress. */
  close(): void {
    this.generation += 1;
    clearInterval(this.watchdog);
    this.watchdog = undefined;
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
}

