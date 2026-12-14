// Resetting this computer's encryption keys for one server: the way back when
// the protected identity or the stored device can't be used any more (a
// Windows profile change or a reset keyring on Linux, a reinstall, a damaged
// record).
import { onLinux } from "../../app/platform.ts";

/** The VoiceError code for a device whose keys can't be used here. */
export const DEVICE_KEYS_CODE = "device_keys";

export const DEVICE_KEYS_MESSAGE = `This computer's encryption keys for this server can't be used. That happens after ${onLinux ? "a keyring reset or a new keyring" : "a Windows profile change"}, a reinstall or a damaged key record. Reset the keys for this server to continue.`;

/** What the native identity and the key store say when a device can't be used. */
const PATTERNS = [
  /protected identity unavailable/i,
  /cannot access this device key/i,
  /this device key could not be used/i,
  /original windows profile/i,
  /stored device keys do not match/i,
];

/** Whether a failure (a VoiceError, an Error, or an ended connection's code and message) is an unusable device. */
export function isDeviceKeyFailure(failure: unknown): boolean {
  if (!failure || typeof failure !== "object") return typeof failure === "string" && PATTERNS.some((pattern) => pattern.test(failure));
  const { code, message } = failure as { code?: unknown; message?: unknown };
  if (code === DEVICE_KEYS_CODE) return true;
  return typeof message === "string" && (message === DEVICE_KEYS_MESSAGE || PATTERNS.some((pattern) => pattern.test(message)));
}

/** The confirmation shown before resetting, wherever it is offered. */
export function resetConfirmText(serverName: string): { title: string; body: string; label: string } {
  return {
    title: "Reset keys for this server",
    body: `This computer gets a new device on ${serverName}, with new keys. Security codes you verified for other people stay. `
      + "Older encrypted messages are readable again only when someone online shares keys with the new device. "
      + "Your old device for this server is removed when it can be found; otherwise the server removes it after 90 days unseen, or you can remove it under Security.",
    label: "Reset keys",
  };
}

export interface ResetSteps {
  /** The old device's ID, when its record can still be read; null otherwise. */
  oldDeviceId(): Promise<string | null>;
  /** Ends any connection to the server and deletes this computer's device and keys for it. */
  forget(): Promise<void>;
  /** Connects again, which makes and registers a new device. */
  reconnect(): Promise<void>;
  /** Removes a device from the server (device.remove). */
  removeDevice(deviceId: string): Promise<unknown>;
}

/**
 * Forgets the device, connects again with a new one, then removes the old
 * device from the server so nobody wraps new keys for it. A failure to read
 * or remove the old device is not a failure of the reset; a failure to
 * reconnect is, and is passed on (the keys are already gone by then, so
 * connecting again later still makes the new device).
 */
export async function resetDeviceKeys(steps: ResetSteps): Promise<void> {
  const old = await steps.oldDeviceId().catch(() => null);
  await steps.forget();
  await steps.reconnect();
  if (old) await steps.removeDevice(old).catch(() => undefined);
}
