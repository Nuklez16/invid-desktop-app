// The server log, as TeamSpeak shows it: who came and went, moved, went
// away or was muted, and files changing. Kept in the state, newest last.

import { loadVoicePrefs } from "./prefs";
import type { LogEntry, LogKind, StateStore } from "./state";
import type { Member } from "./types";

const LOG_MAX = 200;

export class ServerLog {
  private seq = 0;

  constructor(private readonly store: StateStore) {}

  /** Adds an entry, unless the person has muted the log's feed. */
  add(kind: LogKind, icon: string, text: string, who?: Pick<Member, "id" | "username">): void {
    if (loadVoicePrefs().logMuted) return;
    const entry: LogEntry = { seq: ++this.seq, at: Date.now(), kind, icon, text, who: who && { id: who.id, name: who.username } };
    this.store.set({ log: [...this.store.state.log, entry].slice(-LOG_MAX) });
  }

  /** Empties the server log on this computer. */
  clear(): void {
    this.store.set({ log: [] });
  }

  channelName(id: string | null): string {
    return this.store.state.channels.find((channel) => channel.id === id)?.name ?? "a channel";
  }

  /** Writes what changed between two presence lists to the server log. */
  presence(before: Member[], after: Member[]): void {
    const was = new Map(before.map((member) => [member.id, member]));
    const now = new Map(after.map((member) => [member.id, member]));
    for (const member of after) {
      const old = was.get(member.id);
      if (!old) this.add("people", "person_add", "connected", member);
      else if (old.channelId !== member.channelId) {
        this.add("moves", member.channelId ? "swap_horiz" : "logout", member.channelId ? `joined ${this.channelName(member.channelId)}` : `left ${this.channelName(old.channelId)}`, member);
      } else if (old.away !== member.away) {
        this.add("status", "schedule", member.away ? `is away${member.awayMessage ? `: ${member.awayMessage}` : ""}` : "is back", member);
      } else if (old.serverMuted !== member.serverMuted) {
        this.add("status", "mic", `was ${member.serverMuted ? "muted" : "unmuted"} by an admin`, member);
      }
    }
    for (const member of before) if (!now.has(member.id)) this.add("people", "person_remove", "disconnected", member);
  }
}
