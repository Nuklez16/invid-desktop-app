// Pokes, as in TeamSpeak: a pop-up with a sound and an optional short note,
// from one person to another (docs/protocol.md, member.poke). The note is
// sealed to the recipient's devices (e2ee/poke.ts); the server relays it.

import type { KeyManager } from "./keys";
import { notifyPoke } from "./notifications";
import type { ServerLog } from "./serverLog";
import { playSound } from "./sounds";
import type { StateStore } from "./state";

/** At most this many pokes wait on screen; older ones drop off. */
export const POKES_SHOWN = 20;

export interface PokeHost {
  readonly store: StateStore;
  readonly keys: KeyManager;
  readonly log: ServerLog;
  request(op: string, data: Record<string, unknown>): Promise<unknown>;
}

export class Pokes {
  private readonly host: PokeHost;
  private seq = 0;

  constructor(host: PokeHost) {
    this.host = host;
  }

  /** Pokes someone; a note, when given, is sealed so only their devices can read it. */
  async send(userId: number, note: string): Promise<void> {
    const text = note.trim();
    const sealed = text ? await this.host.keys.sealPoke(userId, text) : undefined;
    await this.host.request("member.poke", { userId, ...(sealed ? { sealed } : {}) });
  }

  /** The `poke` event: opens the note, then shows it with the poke sound. */
  async received(frame: Record<string, unknown>): Promise<void> {
    const { store, keys, log } = this.host;
    const from = Number(frame.from);
    if (!Number.isSafeInteger(from)) return;
    const at = typeof frame.at === "number" ? frame.at : Date.now();
    const sealed = frame.sealed ?? null;
    const note = sealed ? await keys.openPoke(from, sealed) : null;
    const state = store.state;
    if (state.phase !== "connected") return;
    const member = state.members.find((item) => item.id === from);
    const name = member?.username ?? "Someone";
    const unreadable = Boolean(sealed) && note === null;
    store.set({ pokes: [...state.pokes, { id: ++this.seq, from: { id: from, name }, at, note, unreadable }].slice(-POKES_SHOWN) });
    playSound("poke");
    log.add("people", "notifications_active", note ? ` poked you: ${note}` : " poked you", member ?? { id: from, username: name });
    if (typeof document !== "undefined" && !document.hasFocus() && state.server) {
      // A click brings the window forward, where the poke is waiting on top.
      void notifyPoke({ serverId: state.server.id, serverName: state.server.name, from: name, note });
    }
  }

  dismiss(id: number): void {
    this.host.store.set({ pokes: this.host.store.state.pokes.filter((poke) => poke.id !== id) });
  }

  dismissAll(): void {
    this.host.store.set({ pokes: [] });
  }
}
