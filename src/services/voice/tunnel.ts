// How the page reaches a voice server. In the app, the native side opens a
// loopback tunnel that carries the connection over TLS and checks the
// server's certificate (src-tauri/src/tunnel.rs), so the page talks to
// 127.0.0.1. In a browser (the test preview) the page connects directly and
// the browser does the checking.

import { invoke, isTauri } from "@tauri-apps/api/core";
import { TrustNeeded, VoiceError } from "./types";

export interface Tunnel {
  /** e.g. http://127.0.0.1:51234 */
  http: string;
  /** e.g. ws://127.0.0.1:51234 */
  ws: string;
  /** The certificate fingerprint to remember; absent when it needs no pin. */
  pin?: string;
  close(): void;
}

interface Opened {
  port: number;
  fingerprint: string;
  trusted: boolean;
}

interface Failure {
  kind: "untrusted" | "changed" | "unreachable";
  fingerprint?: string;
  message?: string;
}

export async function openTunnel(host: string, port: number, pin?: string): Promise<Tunnel> {
  if (!isTauri()) {
    const authority = `${host.includes(":") ? `[${host}]` : host}:${port}`;
    return { http: `https://${authority}`, ws: `wss://${authority}`, close: () => undefined };
  }
  try {
    const opened = await invoke<Opened>("voice_tunnel_open", { host, port, pin: pin ?? null });
    return {
      http: `http://127.0.0.1:${opened.port}`,
      ws: `ws://127.0.0.1:${opened.port}`,
      pin: opened.trusted ? undefined : opened.fingerprint,
      close: () => void invoke("voice_tunnel_close", { port: opened.port }).catch(() => undefined),
    };
  } catch (failure) {
    const { kind, fingerprint, message } = (failure ?? {}) as Failure;
    if ((kind === "untrusted" || kind === "changed") && fingerprint) throw new TrustNeeded(fingerprint, kind === "changed");
    throw new VoiceError("unreachable", message || "Could not reach that server.");
  }
}
