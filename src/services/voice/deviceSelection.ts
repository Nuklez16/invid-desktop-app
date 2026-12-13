// Turns the saved microphone and speaker choices into native endpoint IDs
// for `local.config`. A choice that cannot be found is reported once, and
// tried again only when the choice changes or the system's devices do.

export interface Resolved {
  /** The native ID, "" for the system default, or null when not found. */
  input: string | null;
  output: string | null;
}

type Command = Record<string, unknown>;

export class DeviceSelection {
  private selection = "";
  private ids: [string, string] = ["", ""];
  private endpoints?: { inputId: string; outputId: string };
  private unavailable?: { input: boolean; output: boolean };
  private config?: Command;
  private revision = 0;

  private readonly resolve: (inputId: string, outputId: string) => Promise<Resolved>;
  private readonly send: (command: Command) => void;
  private readonly failed: (input: boolean) => void;

  constructor(
    resolve: (inputId: string, outputId: string) => Promise<Resolved>,
    send: (command: Command) => void,
    failed: (input: boolean) => void,
  ) {
    this.resolve = resolve;
    this.send = send;
    this.failed = failed;
  }

  /** WebView IDs are origin-specific. Match a selected device only when
   * both lists identify a single endpoint in the requested direction. */
  configure(command: Command, inputId: string, outputId: string): void {
    this.config = command;
    this.ids = [inputId, outputId];
    const selection = JSON.stringify(this.ids);
    if (selection === this.selection) {
      if (this.endpoints) this.send(this.apply(command));
      return;
    }
    const revision = ++this.revision;
    this.selection = selection;
    this.endpoints = this.unavailable = undefined;
    if (!inputId && !outputId) {
      this.endpoints = { inputId, outputId };
      return this.send(this.apply(command));
    }
    this.send({ ...command, inputId: "", outputId: "", muted: true, deafened: true });
    void this.resolve(inputId, outputId).then(({ input, output }) => {
      if (revision !== this.revision || !this.config) return;
      this.settle({ inputId: input ?? "", outputId: output ?? "" }, input === null, output === null);
    }, () => {
      if (revision === this.revision && this.config) this.settle({ inputId: "", outputId: "" }, true, false);
    });
  }

  /** The system's devices changed: try a missing choice again. */
  devicesChanged(): void {
    if (!this.unavailable || !this.config) return;
    this.selection = "";
    this.configure(this.config, ...this.ids);
  }

  /** Leaving voice: forget the settings and any pending lookup. */
  reset(): void {
    this.config = this.endpoints = this.unavailable = undefined;
    this.revision++;
    this.selection = "";
  }

  private settle(endpoints: { inputId: string; outputId: string }, input: boolean, output: boolean): void {
    this.endpoints = endpoints;
    this.unavailable = input || output ? { input, output } : undefined;
    this.send(this.apply(this.config!));
    // Once per lookup: the handler mutes, which calls configure again with
    // the same choice, and that must not look the devices up again.
    if (this.unavailable) this.failed(input);
  }

  private apply(command: Command): Command {
    const missing = this.unavailable;
    return {
      ...command,
      ...this.endpoints,
      ...(missing?.input && { muted: true }),
      ...(missing?.output && { deafened: true }),
    };
  }
}
