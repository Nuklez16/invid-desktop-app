import { resolveAudio } from "./audioDevices";
import { Channel, invoke } from "@tauri-apps/api/core";
import type { Tunnel } from "./tunnel";

/** Protocol 2 requests and events. The tunnel owns both reliable streams. */
export class NativeConnection {
  private status: "connecting" | "open" | "closed" = "connecting";
  get open(): boolean {
    return this.status === "open";
  }
  onmessage: ((event: MessageEvent<string>) => void) | null = null;
  onclose: (() => void) | null = null;
  readonly port: number;
  private selection = "";
  private endpoints?: { inputId: string; outputId: string };
  private config?: Record<string, unknown>;
  private revision = 0;

  constructor(tunnel: Tunnel, ticket: string) {
    this.port = Number(new URL(tunnel.http).port);
    const events = new Channel<string | null>();
    events.onmessage = (record) => {
      if (this.status === "closed") return;
      if (record === null) return this.close();
      this.status = "open";
      this.onmessage?.(new MessageEvent("message", { data: record }));
    };
    void invoke("voice_native_open", { port: this.port, ticket, events }).catch(() => this.close());
  }

  text(command: Record<string, unknown>): Promise<Record<string, unknown>> {
    if (!this.open) return Promise.reject(new Error("Closed connection"));
    return invoke("voice_native_text", { port: this.port, command });
  }

  send(record: string): void {
    const text = String(JSON.parse(record).op).startsWith("text.");
    void invoke("voice_native_send", { port: this.port, record, text, local: false }).catch(() => this.close());
  }

  /** WebView IDs are origin-specific. Match a selected device only when
   * both lists identify a single endpoint in the requested direction. */
  configure(command: Record<string, unknown>, inputId: string, outputId: string): void {
    this.config = command;
    const selection = JSON.stringify([inputId, outputId]);
    if (selection === this.selection) {
      if (this.endpoints) this.local({ ...command, ...this.endpoints });
      return;
    }
    const revision = ++this.revision;
    this.selection = selection;
    this.endpoints = undefined;
    if (!inputId && !outputId) {
      this.endpoints = { inputId, outputId };
      return this.local({ ...command, ...this.endpoints });
    }
    this.local({ ...command, inputId: "", outputId: "", muted: true, deafened: true });
    void resolveAudio(inputId, outputId).then(({ input, output }) => {
      if (revision !== this.revision || !this.config) return;
      this.endpoints = { inputId: input ?? "", outputId: output ?? "" };
      if (input === null || output === null) {
        this.selection = "";
        this.local({ ...this.config, ...this.endpoints, muted: true, deafened: output === null || this.config.deafened });
        this.failure(input === null);
      } else this.local({ ...this.config, ...this.endpoints });
    }).catch(() => {
      if (revision === this.revision) {
        this.selection = "";
        this.failure(true);
      }
    });
  }

  private failure(input: boolean): void {
    const data = JSON.stringify({ event: "native.failure", input });
    this.onmessage?.(new MessageEvent("message", { data }));
  }

  local(command: Record<string, unknown>): void {
    if (!this.open) return;
    if (command.op === "local.leave") {
      this.config = undefined;
      this.revision++;
      this.selection = "";
    }
    void invoke("voice_native_send", { port: this.port, record: JSON.stringify(command), text: false, local: true })
      .catch(() => this.close());
  }

  close(): void {
    if (this.status === "closed") return;
    this.status = "closed";
    this.onclose?.();
    this.onmessage = this.onclose = null;
  }
}
