import { invoke, isTauri } from "@tauri-apps/api/core";

export type VoiceDevice = Pick<MediaDeviceInfo, "deviceId" | "kind" | "label">;
const native = () => invoke<[string, string, boolean][]>("voice_native_devices");
const browser = async () => (await navigator.mediaDevices?.enumerateDevices() ?? [])
  .filter((device) => !!device.deviceId && !["default", "communications"].includes(device.deviceId));

/** Keep WebView IDs where the two device lists match so saved preferences
 * and notification sounds can still use them. WASAPI IDs disambiguate
 * duplicate labels and work before the browser grants label access. */
async function endpoints() {
  const [web, devices] = await Promise.all([browser().catch(() => []), native()]);
  return devices.map(([id, label, input]) => {
    const kind = input ? "audioinput" as const : "audiooutput" as const;
    const matches = web.filter((d) => d.kind === kind && d.label === label);
    const unique = label && matches.length === 1 && devices.filter(([, name, capture]) => name === label && input === capture).length === 1;
    return { kind, label, id, deviceId: unique ? matches[0].deviceId : "wasapi:" + id };
  });
}

export async function voiceDevices(): Promise<VoiceDevice[]> {
  return isTauri() ? endpoints() : browser();
}

export async function resolveAudio(inputId: string, outputId: string) {
  const devices = inputId || outputId ? await endpoints() : [];
  const resolve = (id: string, kind: MediaDeviceKind) => !id ? "" :
    devices.find((d) => d.kind === kind && (d.deviceId === id || "wasapi:" + d.id === id))?.id ?? null;
  return { input: resolve(inputId, "audioinput"), output: resolve(outputId, "audiooutput") };
}
