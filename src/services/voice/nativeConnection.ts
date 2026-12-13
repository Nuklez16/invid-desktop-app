import { resolveAudio } from "./audioDevices";
import { DeviceSelection } from "./deviceSelection";
import { Channel, invoke } from "@tauri-apps/api/core";
import type { Tunnel } from "./tunnel";

/** Only a closed session ends the connection; a busy queue drops one record. */
const closed = (error: unknown) => !String(error).includes("busy");

/** Protocol 2 requests and events. The tunnel owns both reliable streams. */
export class NativeConnection {
  private status: "connecting" | "open" | "closed" = "connecting";
  get open(): boolean {
    return this.status === "open";
  }
  onmessage: ((event: MessageEvent<string>) => void) | null = null;
  onclose: (() => void) | null = null;
  readonly port: number;
  private readonly devices = new DeviceSelection(resolveAudio, (command) => this.local(command), (input) => this.failure(input));
  private readonly devicesChanged = () => this.devices.devicesChanged();

  constructor(tunnel: Tunnel, ticket: string) {
    this.port = Number(new URL(tunnel.http).port);
    const events = new Channel<string | null>();
    events.onmessage = (record) => {
      if (this.status === "closed") return;
      if (record === null) return this.close();
      this.status = "open";
      this.onmessage?.(new MessageEvent("message", { data: record }));
    };
    navigator.mediaDevices?.addEventListener("devicechange", this.devicesChanged);
    void invoke("voice_native_open", { port: this.port, ticket, events }).catch(() => this.close());
  }

  text(command: Record<string, unknown>): Promise<Record<string, unknown>> {
    if (!this.open) return Promise.reject(new Error("Closed connection"));
    return invoke("voice_native_text", { port: this.port, command });
  }

  send(record: string): void {
    const text = String(JSON.parse(record).op).startsWith("text.");
    void invoke("voice_native_send", { port: this.port, record, text, local: false }).catch((error) => {
      if (closed(error)) this.close();
    });
  }

  configure(command: Record<string, unknown>, inputId: string, outputId: string): void {
    this.devices.configure(command, inputId, outputId);
  }

  private failure(input: boolean): void {
    const data = JSON.stringify({ event: "native.failure", input });
    this.onmessage?.(new MessageEvent("message", { data }));
  }

  local(command: Record<string, unknown>): void {
    if (!this.open) return;
    if (command.op === "local.leave") this.devices.reset();
    void invoke("voice_native_send", { port: this.port, record: JSON.stringify(command), text: false, local: true })
      .catch((error) => {
        if (closed(error)) this.close();
      });
  }

  close(): void {
    if (this.status === "closed") return;
    this.status = "closed";
    navigator.mediaDevices?.removeEventListener("devicechange", this.devicesChanged);
    this.devices.reset();
    this.onclose?.();
    this.onmessage = this.onclose = null;
  }
}
