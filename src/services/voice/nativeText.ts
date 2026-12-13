// MLS application messages on the text stream, independent of the durable
// encrypted archive. Group events must stay in order across async pin checks.
import { unb64 } from "./e2ee/codec.ts";
import { sha384 } from "./e2ee/primitives.ts";
import type { Frame } from "./connection";
import type { NativeConnection } from "./nativeConnection";
import type { KeyManager } from "./keys";
import type { TextMessage } from "./types";
import { VoiceError } from "./types.ts";

export class NativeText {
  /** Events stay in order within a channel; one channel's negotiation does not hold up another's messages. */
  private chains = new Map<string, Promise<void>>();
  private readonly ready = new Map<string, string>();
  private readonly pending = new Set<(channel?: string, failed?: boolean) => void>();
  // MLS senders cannot decrypt their own records. Match the exact local send once.
  private readonly sent = new Map<string, { channelId: string; generation: string; epoch: number; digest: Uint8Array }>();
  private device = "";
  private closed = false;
  private readonly rosters = new Map<string, unknown>();
  private readonly generations = new Map<string, string>();

  close(): void {
    this.closed = true;
    for (const wake of this.pending) wake();
    this.sent.clear();
    this.ready.clear();
    this.generations.clear();
    this.rosters.clear();
  }

  private readonly link: NativeConnection;
  private readonly server: string;
  private readonly keys: KeyManager;
  private readonly request: (op: string, data: Frame) => Promise<Frame>;

  constructor(link: NativeConnection, server: string, keys: KeyManager, request: (op: string, data: Frame) => Promise<Frame>) {
    this.link = link;
    this.server = server;
    this.keys = keys;
    this.request = request;
  }

  handle(frame: Frame, apply: () => void, failed: () => void): void {
    const key = String(frame.channelId ?? (frame.message as TextMessage | undefined)?.channelId ?? "");
    const next = (this.chains.get(key) ?? Promise.resolve()).then(async () => {
      if (this.closed) return;
      const event = String(frame.event);
      if (event === "message" || event === "message.updated") {
        const message = frame.message as TextMessage;
        const sealed = message.sealed;
        if (message.deleted && (message.body !== "" || sealed !== null)) throw new Error("Unexpected deleted content");
        if (event === "message" || frame.edited === true) {
          if (!this.keys.trustsRoster(this.rosters.get(message.channelId)) ||
              !sealed || sealed.v !== 2 || !sealed.generation || typeof sealed.mls !== "string" || !sealed.mls ||
              message.deleted || message.body !== "" || this.ready.get(message.channelId) !== sealed.generation) {
            throw new Error("Unexpected live message");
          }
          let digest: Uint8Array;
          if (sealed.device === this.device) {
            const sent = this.sent.get(sealed.mls);
            if (!sent || sent.channelId !== message.channelId || sent.generation !== sealed.generation ||
                sent.epoch !== sealed.epoch) throw new Error("Unexpected local echo");
            this.sent.delete(sealed.mls);
            digest = sent.digest;
          } else {
            const { body } = await this.link.text({ op: "open", channelId: message.channelId,
              generation: sealed.generation, device: sealed.device, epoch: sealed.epoch, mls: sealed.mls });
            if (typeof body !== "string") throw new Error("Invalid live record");
            digest = await sha384(unb64(body));
          }
          if (this.closed) return;
          this.keys.liveMessage(sealed, digest);
        }
        apply();
        return;
      }
      const channelId = String(frame.channelId);
      const generation = String(frame.generation);
      const context = { channelId, generation };
      if (event === "text.failed" || event === "text.expired") {
        if (this.generations.get(channelId) !== generation) return;
        for (const [packet, sent] of this.sent) if (sent.channelId === channelId) this.sent.delete(packet);
        if (event === "text.failed") {
          for (const wake of this.pending) wake(channelId, true);
          failed();
        }
        this.ready.delete(channelId);
        this.generations.delete(channelId);
        this.rosters.delete(channelId);
        await this.link.text({ op: "expire", ...context });
      } else if (event === "text.ready") {
        if (this.generations.get(channelId) !== generation) return;
        if (!this.keys.trustsRoster(this.rosters.get(channelId))) throw new Error("Unverified group");
        this.ready.set(channelId, generation);
        for (const wake of this.pending) wake(channelId);
      } else if (event === "text.roster") {
        this.ready.delete(channelId);
        this.generations.set(channelId, generation);
        this.rosters.delete(channelId);
        const identity = await this.keys.approveRoster(frame.roster);
        if (this.closed) return;
        this.rosters.set(channelId, frame.roster);
        this.device = identity.device;
        const response = await this.link.text({ op: "roster", ...context, server: this.server, roster: frame.roster, ...identity });
        await this.request("text.package", { ...context, package: response.package });
        if (response.confirmation) await this.request("text.confirm", { ...context, confirmation: response.confirmation });
      } else if (event === "text.packages" || event === "text.welcome") {
        const response = await this.link.text({ ...context, op: event.slice(5), packages: frame.packages, welcome: frame.welcome });
        // As leader, a reader's key package failed: name that device. The
        // server leaves it out and retries with the others; no notice, as
        // text keeps working for everyone else.
        if (typeof response.rejected === "string") {
          await this.request("text.reject", { ...context, device: response.rejected });
          return;
        }
        if (response.welcome) await this.request("text.welcome", { ...context, welcome: response.welcome });
        await this.request("text.confirm", { ...context, confirmation: response.confirmation });
      } else apply();
    }).catch((error) => {
      // The next ordered roster supersedes replies to an expired exchange.
      if (!(error instanceof VoiceError && error.code === "stale")) failed();
    });
    this.chains.set(key, next);
    void next.then(() => {
      if (this.chains.get(key) === next) this.chains.delete(key);
    });
  }

  async seal(channelId: string, epoch: number, body: string): Promise<{ generation: string; mls: string }> {
    const response = await this.request("text.prepare", { channelId });
    if (this.closed) throw new VoiceError("closed", "The connection has closed.");
    let generation = String(response.generation);
    if (this.ready.get(channelId) !== generation) {
      await new Promise<void>((resolve, reject) => {
        const timer = window.setTimeout(() => {
          this.pending.delete(wake);
          reject(new VoiceError("timeout", "The channel's devices haven't confirmed encryption yet."));
        }, 55_000);
        const wake = (channel?: string, failed = false) => {
          if (!this.closed && channel !== channelId) return;
          const current = this.ready.get(channelId);
          if (!this.closed && !current && !failed) return;
          this.pending.delete(wake);
          clearTimeout(timer);
          if (failed) return reject(new VoiceError("no_key", "Encryption could not be confirmed. Check device security codes and retry."));
          if (this.closed || !current) return reject(new VoiceError("closed", "The connection has closed."));
          generation = current;
          resolve();
        };
        this.pending.add(wake);
      });
    }
    if (!this.keys.trustsRoster(this.rosters.get(channelId))) throw new VoiceError("identity", "Verify the changed device keys before sending.");
    const digest = await sha384(unb64(body));
    const { mls } = await this.link.text({ op: "seal", channelId, generation, epoch, body });
    if (typeof mls !== "string") throw new VoiceError("no_key", "The channel is missing its encryption keys.");
    if (this.closed || !this.keys.trustsRoster(this.rosters.get(channelId)) || this.ready.get(channelId) !== generation) throw new VoiceError("stale", "Channel encryption changed. Retry sending.");
    if (this.sent.size >= 64) this.sent.delete(this.sent.keys().next().value!);
    this.sent.set(mls, { channelId, generation, epoch, digest });
    return { generation, mls };
  }
}
