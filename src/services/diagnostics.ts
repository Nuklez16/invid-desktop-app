// "Copy diagnostics": a plain-text report someone can paste into a bug report.
// It holds the app and Windows versions, the connected server's address,
// protocol and features, the connection and media state, the audio devices in
// use and the last few notices and failures. It never holds message content,
// other people's names, keys, tickets, passes, tokens, security codes or file
// names: events are recorded as short app-written lines and every line of
// free text is redacted again when the report is built.

export type DiagnosticKind = "toast" | "error" | "native" | "connection";

export interface DiagnosticEvent {
  at: number;
  kind: DiagnosticKind;
  text: string;
}

/** How many recent events the report keeps. */
export const DIAGNOSTIC_EVENTS_MAX = 50;
/** One event's text is cut to this many characters. */
const EVENT_TEXT_MAX = 200;

const events: DiagnosticEvent[] = [];

/** Records a notice, failure or state change for the next report (in memory only). */
export function recordDiagnostic(kind: DiagnosticKind, text: string, at = Date.now()): void {
  events.push({ at, kind, text: text.slice(0, EVENT_TEXT_MAX) });
  if (events.length > DIAGNOSTIC_EVENTS_MAX) events.splice(0, events.length - DIAGNOSTIC_EVENTS_MAX);
}

export function diagnosticEvents(): DiagnosticEvent[] {
  return [...events];
}

export function clearDiagnostics(): void {
  events.length = 0;
}

const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/**
 * Removes what must never leave this computer from a line of free text:
 * `scrub` (people's names) wherever they appear, quoted text (message
 * content), file names, security codes, e-mail addresses, `name=value`
 * secrets, signed passes and any long key-like run of hex or base64.
 */
export function redactText(text: string, scrub: readonly string[] = []): string {
  let out = text;
  // Longest first, so "Ana Maria" goes before "Ana".
  for (const name of [...new Set(scrub)].filter((item) => item.trim().length >= 2).sort((a, b) => b.length - a.length)) {
    out = out.replace(new RegExp(`(?<![\\p{L}\\p{N}])${escape(name.trim())}(?![\\p{L}\\p{N}])`, "giu"), "[person]");
  }
  return out
    // Quoted text: what someone wrote, a file or channel name in quotes.
    .replace(/"[^"]*"|“[^”]*”|‘[^’]*’|«[^»]*»/g, "[text]")
    .replace(/\b(token|ticket|pass(?:word)?|key|secret|credential|code|session|proof)\b(\s*[=:]\s*)\S+/gi, "$1$2[redacted]")
    .replace(/[\w.+-]+@[\w-]+(?:\.[\w-]+)+/g, "[email]")
    // A signed pass or JWT: three base64url parts.
    .replace(/[\w-]{10,}\.[\w-]{10,}\.[\w-]{10,}/g, "[redacted]")
    // Security codes: groups of digits.
    .replace(/\b\d{4,6}(?:[ -]\d{4,6}){2,}\b/g, "[code]")
    // Key-like runs: hex of 24+ or base64(url) of 20+ characters.
    .replace(/\b[0-9a-f]{24,}\b/gi, "[redacted]")
    .replace(/[A-Za-z0-9+/_-]{20,}={0,2}/g, (run) => (/[0-9]/.test(run) && /[A-Za-z]/.test(run) ? "[redacted]" : run))
    // File names: a name with a usual extension.
    .replace(/[^\s/\\:]+(?: [^\s/\\:]+)*\.(?:png|jpe?g|gif|webp|bmp|svg|heic|mp[34]|m4a|wav|ogg|flac|mov|avi|mkv|webm|txt|md|pdf|docx?|xlsx?|pptx?|csv|json|zip|rar|7z|gz|exe|msi|iso|log)\b/gi, "[file]");
}

export interface DiagnosticsInput {
  appVersion: string;
  /** "Windows NT 10.0", "Linux x86_64", or what is known. */
  os: string;
  server: { host: string; port: number; protocol: number | null; features: readonly string[] } | null;
  /** The connection phase, media status and the native session ("open", "closed" or "none"). */
  connection: { phase: string; media: string; native: string };
  /** Recent media figures (round trip, jitter target, concealment, audio tick), numbers only. */
  media: Record<string, number> | null;
  /** The audio devices in use, by name ("System default" when none was chosen). */
  devices: { input: string; output: string };
  events: readonly DiagnosticEvent[];
  /** People's names to keep out of the report. */
  scrub: readonly string[];
  /** When the report was made. */
  at?: number;
}

const stamp = (at: number) => new Date(at).toISOString();

/** The report as plain text. Free text is redacted; figures are kept only if they are finite numbers. */
export function buildReport(input: DiagnosticsInput): string {
  const clean = (text: string) => redactText(text, input.scrub);
  const lines = [
    "Invid Desktop diagnostics",
    `Made: ${stamp(input.at ?? Date.now())}`,
    `App: ${clean(input.appVersion)}`,
    `OS: ${clean(input.os)}`,
    "",
    "Server",
  ];
  if (input.server) {
    lines.push(
      `  Address: ${input.server.host}:${input.server.port}`,
      `  Protocol: ${input.server.protocol ?? "unknown"}`,
      `  Features: ${input.server.features.map(clean).join(", ") || "none"}`,
    );
  } else lines.push("  Not connected");
  lines.push(
    "",
    "Connection",
    `  Phase: ${clean(input.connection.phase)}`,
    `  Media: ${clean(input.connection.media)}`,
    `  Native session: ${clean(input.connection.native)}`,
    "",
    "Media",
  );
  const figures = Object.entries(input.media ?? {}).filter(([, value]) => typeof value === "number" && Number.isFinite(value));
  if (figures.length) for (const [name, value] of figures) lines.push(`  ${clean(name)}: ${value}`);
  else lines.push("  No figures yet");
  lines.push(
    "",
    "Audio devices",
    `  Microphone: ${clean(input.devices.input) || "System default"}`,
    `  Speakers: ${clean(input.devices.output) || "System default"}`,
    "",
    `Recent events (last ${DIAGNOSTIC_EVENTS_MAX})`,
  );
  const recent = input.events.slice(-DIAGNOSTIC_EVENTS_MAX);
  if (recent.length) for (const event of recent) lines.push(`  ${stamp(event.at)} ${event.kind}: ${clean(event.text)}`);
  else lines.push("  None");
  return lines.join("\n") + "\n";
}
