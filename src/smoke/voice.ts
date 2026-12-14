// `--smoke-test=voice` (src-tauri/src/smoke.rs): Linux voice from inside the
// app, through the commands the app itself calls. Each check throws with what
// went wrong; main.ts reports it.
import { Channel, invoke } from "@tauri-apps/api/core";

const b64url = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const fromB64url = (text: string) => Uint8Array.from(atob(text.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));

/** The sound server lists at least one microphone and one output. */
async function devices(): Promise<string> {
  const items = await invoke<[string, string, boolean][]>("voice_native_devices");
  const inputs = items.filter(([, , capture]) => capture).length;
  if (!inputs || inputs === items.length) throw new Error(`devices: ${inputs} microphones, ${items.length - inputs} outputs`);
  return `${inputs} in, ${items.length - inputs} out`;
}

/** A voice key made in the keyring signs, and the signature verifies. */
async function identity(): Promise<string> {
  const device = b64url(crypto.getRandomValues(new Uint8Array(16)));
  const made = await invoke<{ credential: string; ed25519: string }>("voice_identity", { request: { op: "create", device } });
  const message = new TextEncoder().encode(`invid-device-proof-v2\n["smoke","${device}"]`);
  const signature = fromB64url(await invoke<string>("voice_identity", { request: { op: "sign", device, credential: made.credential, data: b64url(message) } }));
  if (signature.length !== 64) throw new Error(`identity: a ${signature.length}-byte signature`);
  const key = await crypto.subtle.importKey("raw", fromB64url(made.ed25519), { name: "Ed25519" }, false, ["verify"]).catch(() => null);
  if (key && !(await crypto.subtle.verify({ name: "Ed25519" }, key, signature, message))) throw new Error("identity: the signature doesn't verify");
  return key ? "signed and verified" : "signed";
}

/** The microphone test opens both devices and reports levels for a while. */
async function monitor(): Promise<string> {
  const id = "smoke";
  let meters = 0;
  let failed = false;
  const events = new Channel<[boolean, boolean, number] | null>();
  events.onmessage = (message) => {
    if (message === null) failed = true;
    else meters += 1;
  };
  const options = {
    inputId: "", outputId: "", outputVolume: 0,
    echoCancellation: true, autoGainControl: true, noiseSuppression: true,
    sensitivity: -50, autoSensitivity: false, voiceReleaseMs: 200, pttReleaseMs: 100,
    transmit: "continuous", held: false, allowed: true,
  };
  await invoke("voice_monitor_start", { id, options, events });
  await new Promise((resolve) => setTimeout(resolve, 3000));
  await invoke("voice_monitor", { id, options: null });
  if (failed || meters < 5) throw new Error(`monitor: ${meters} level reports${failed ? ", then it failed" : ""}`);
  return `${meters} level reports`;
}

export async function voiceChecks(): Promise<string> {
  return [await devices(), await identity(), await monitor()].join("; ");
}
