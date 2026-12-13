import { ed25519 } from '@noble/curves/ed25519.js';
import { b64, deviceSigInput, unb64 } from './codec.ts';
import { verifyBundle } from './device.ts';
import { randomBytes } from './primitives.ts';
import type { Device, DeviceBundle } from './types.ts';

export const nativeKeys = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

async function operation<T>(request: object): Promise<T> {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<T>('voice_identity', { request });
}

export async function signDevice(device: Device, input: Uint8Array): Promise<string> {
  if (device.secrets) return b64(ed25519.sign(input, device.secrets.ed25519));
  return operation({ op: 'sign', device: device.bundle.deviceId, credential: device.credential, data: b64(input) });
}

export async function wrappingKey(device: Device, info: Uint8Array) {
  return unb64(await operation<string>({
    op: 'derive', device: device.bundle.deviceId, credential: device.credential, data: b64(info),
  }), 32);
}

export async function protectedDevice(userId: number, previous?: {bundle: DeviceBundle; secrets: object}): Promise<Device> {
  const deviceId = previous?.bundle.deviceId ?? b64(randomBytes(16));
  const { credential, x25519, mlkem, ed25519 } = await operation<{
    credential: string; x25519: string; mlkem: string; ed25519: string;
  }>({ op: previous ? 'import' : 'create', device: deviceId, secrets: previous?.secrets });
  const fields = { v: 1 as const, userId, deviceId, x25519, mlkem, ed25519, createdAt: previous?.bundle.createdAt ?? Date.now() };
  // Round-trip through DPAPI before replacing the encrypted legacy record.
  const sig = await signDevice({ credential, bundle: { ...fields, sig: '' } }, deviceSigInput(fields));
  const bundle = { ...fields, sig };
  if (!verifyBundle(bundle) || (previous && (!verifyBundle(previous.bundle) || previous.bundle.sig !== sig))) {
    throw new Error('The stored device keys do not match this identity.');
  }
  return { bundle, credential };
}
