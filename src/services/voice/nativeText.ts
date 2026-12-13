// MLS application messages on the text stream, independent of the durable
// encrypted archive. Group events must stay in order across async pin checks.
import type { Frame } from "./connection";
import type { NativeConnection } from "./nativeConnection";
import type { KeyManager } from "./keys";
import type { TextMessage } from "./types";
import { VoiceError } from "./types";

export class NativeText {
  private chain = Promise.resolve();
  private readonly ready = new Map<string, string>();
  private readonly pending = new Set<(channel?: string) => void>();
  private device = "";
  private closed = false;
  private readonly generations = new Map<string, string>();

  close(): void {
    this.closed = true;
    for (const wake of this.pending) wake();
    this.ready.clear();
    this.generations.clear();
  }

  constructor(
    private readonly link: NativeConnection,
    private readonly server: string,
    private readonly keys: KeyManager,
    private readonly request: (op: string, data: Frame) => Promise<Frame>,
  ) {}

  handle(frame: Frame, apply: () => void, failed: () => void): void {
    this.chain = this.chain.then(async () => {
      if (this.closed) return;
      const event = String(frame.event);
      if (event === "message" || event === "message.updated") {
        const message = frame.message as TextMessage;
        const sealed = message.sealed;
        if ((event === "message" || frame.edited === true) && sealed && sealed.device !== this.device) {
          if (sealed.v !== 2 || !sealed.generation || this.ready.get(message.channelId) !== sealed.generation) {
            throw new Error("Unexpected live message");
          }
          const { body } = await this.link.text({ op: "open", channelId: message.channelId,
            generation: sealed.generation, device: sealed.device, epoch: sealed.epoch, mls: sealed.mls });
          this.keys.liveMessage(sealed, String(body));
        }
        apply();
        return;
      }
      const channelId = String(frame.channelId);
      const generation = String(frame.generation);
      const context = { channelId, generation };
      if (event === "text.expired") {
        if (this.generations.get(channelId) !== generation) return;
        this.ready.delete(channelId);
        this.generations.delete(channelId);
        await this.link.text({ op: "expire", ...context });
      } else if (event === "text.ready") {
        if (this.generations.get(channelId) !== generation) return;
        this.ready.set(channelId, generation);
        for (const wake of this.pending) wake(channelId);
      } else if (event === "text.roster") {
        this.ready.delete(channelId);
        this.generations.set(channelId, generation);
        const identity = await this.keys.approveRoster(frame.roster);
        this.device = identity.device;
        const response = await this.link.text({ op: "roster", ...context, server: this.server, roster: frame.roster, ...identity });
        await this.request("text.package", { ...context, package: response.package });
        if (response.confirmation) await this.request("text.confirm", { ...context, confirmation: response.confirmation });
      } else if (event === "text.packages" || event === "text.welcome") {
        const response = await this.link.text({ ...context, op: event.slice(5), packages: frame.packages, welcome: frame.welcome });
        if (response.welcome) await this.request("text.welcome", { ...context, welcome: response.welcome });
        await this.request("text.confirm", { ...context, confirmation: response.confirmation });
      } else apply();
    }).catch((error) => {
      // The next ordered roster supersedes replies to an expired exchange.
      if (!(error instanceof VoiceError && error.code === "stale")) failed();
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
        const wake = (channel?: string) => {
          if (!this.closed && channel !== channelId) return;
          const current = this.ready.get(channelId);
          if (!this.closed && !current) return;
          this.pending.delete(wake);
          clearTimeout(timer);
          if (this.closed || !current) return reject(new VoiceError("closed", "The connection has closed."));
          generation = current;
          resolve();
        };
        this.pending.add(wake);
      });
    }
    const { mls } = await this.link.text({ op: "seal", channelId, generation, epoch, body });
    if (typeof mls !== "string") throw new VoiceError("no_key", "The channel is missing its encryption keys.");
    return { generation, mls };
  }
}
