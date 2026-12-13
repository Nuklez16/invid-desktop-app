import { copyText } from "../../components/contextMenu";
import { buildReport, diagnosticEvents } from "../../services/diagnostics";
import { voiceDevices } from "../../services/voice/audioDevices";
import { loadVoicePrefs } from "../../services/voice/bookmarks";
import type { VoiceClient } from "../../services/voice/client";

/** "Windows NT 10.0" from the WebView, or "Unknown". */
const windowsVersion = () => /Windows NT [\d.]+/.exec(navigator.userAgent)?.[0] ?? (navigator.userAgent.includes("Windows") ? "Windows" : "Unknown");

/**
 * Builds the diagnostics report (see services/diagnostics.ts) and copies it.
 * People's names known to this connection are scrubbed from it.
 */
export async function copyDiagnostics(voice: VoiceClient): Promise<boolean> {
  const prefs = loadVoicePrefs();
  const devices = await voiceDevices().catch(() => []);
  const name = (id: string, kind: MediaDeviceKind) => !id ? "" : devices.find((device) => device.kind === kind && device.deviceId === id)?.label || "Saved device, not found";
  const { server, phase, media, native } = voice.diagnostics();
  const state = voice.state;
  const scrub = [
    ...state.members.map((member) => member.username),
    ...(state.knownMembers ?? []).map((member) => member.name),
    state.me?.username ?? "",
  ];
  const report = buildReport({
    appVersion: __APP_VERSION__,
    os: windowsVersion(),
    server,
    connection: { phase, media, native },
    media: await voice.mediaFigures(),
    devices: { input: name(prefs.inputId, "audioinput"), output: name(prefs.outputId, "audiooutput") },
    events: diagnosticEvents(),
    scrub,
  });
  return copyText(report);
}
