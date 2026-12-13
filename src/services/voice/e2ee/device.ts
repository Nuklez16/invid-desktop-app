// Device identity: three key pairs, a self-signed public bundle, and the security code people
// compare to detect a device the server slipped in.
import { ed25519, x25519 } from '@noble/curves/ed25519.js';
import { ml_kem768 } from '@noble/post-quantum/ml-kem.js';
import { b64, compareIds, concat, deviceSigInput, unb64 } from './codec.ts';
import { randomBytes, sha384 } from './primitives.ts';
import type { Device, DeviceBundle, DeviceSecrets } from './types.ts';

export const DEVICE_ID_BYTES = 16;
export const X25519_PUB_BYTES = 32;
export const MLKEM_PUB_BYTES = 1184;
export const MLKEM_CT_BYTES = 1088;
export const ED25519_PUB_BYTES = 32;
export const SIG_BYTES = 64;

/** userId 0 is the server's history device (docs/e2ee.md, "History for newcomers"). */
export function createDevice(userId: number, createdAt = Date.now()): Device & { secrets: DeviceSecrets } {
  if (!Number.isSafeInteger(userId) || userId < 0) throw new Error('invalid userId');
  const x = x25519.keygen();
  const kem = ml_kem768.keygen();
  const ed = ed25519.keygen();
  const bundle = signBundle(
    {
      v: 1,
      userId,
      deviceId: b64(randomBytes(DEVICE_ID_BYTES)),
      x25519: b64(x.publicKey),
      mlkem: b64(kem.publicKey),
      ed25519: b64(ed.publicKey),
      createdAt,
    },
    ed.secretKey,
  );
  return { bundle, secrets: { x25519: x.secretKey, mlkem: kem.secretKey, ed25519: ed.secretKey } };
}

export function signBundle(unsigned: Omit<DeviceBundle, 'sig'>, ed25519Secret: Uint8Array): DeviceBundle {
  const { v, userId, deviceId, x25519: x, mlkem, ed25519: ed, createdAt } = unsigned;
  const fields = { v, userId, deviceId, x25519: x, mlkem, ed25519: ed, createdAt };
  return { ...fields, sig: b64(ed25519.sign(deviceSigInput(fields), ed25519Secret)) };
}

/** Checks shape, key sizes and the self-signature. Never throws. */
export function verifyBundle(bundle: unknown): bundle is DeviceBundle {
  try {
    if (!bundle || typeof bundle !== 'object') return false;
    const b = bundle as DeviceBundle;
    // userId 0 is valid: the server's history device. Trusting it is the app's decision.
    if (b.v !== 1 || !Number.isSafeInteger(b.userId) || b.userId < 0 || !Number.isSafeInteger(b.createdAt)) return false;
    unb64(b.deviceId, DEVICE_ID_BYTES);
    unb64(b.x25519, X25519_PUB_BYTES);
    unb64(b.mlkem, MLKEM_PUB_BYTES);
    const pub = unb64(b.ed25519, ED25519_PUB_BYTES);
    const sig = unb64(b.sig, SIG_BYTES);
    // RFC 8032 strict verification (zip215: false) so a signature has a single valid encoding.
    return ed25519.verify(sig, deviceSigInput(b), pub, { zip215: false });
  } catch {
    return false;
  }
}

/** True when two bundles carry the same device and keys (ignores createdAt and sig). */
export function sameDeviceKeys(a: DeviceBundle, b: DeviceBundle): boolean {
  return a.deviceId === b.deviceId && a.x25519 === b.x25519 && a.mlkem === b.mlkem && a.ed25519 === b.ed25519;
}

/**
 * Security code for one person: first 30 bytes of SHA-384 over their devices (sorted by deviceId,
 * each ed25519 ‖ x25519 ‖ mlkem), read as 12 big-endian 20-bit numbers, each mod 100000.
 */
export async function securityCode(bundles: DeviceBundle[]): Promise<string> {
  if (bundles.length === 0) throw new Error('no devices');
  if (bundles.some((b) => b.userId !== bundles[0].userId)) throw new Error('devices of more than one person');
  const sorted = [...bundles].sort((a, b) => compareIds(a.deviceId, b.deviceId));
  const input = concat(
    ...sorted.flatMap((b) => [unb64(b.ed25519, ED25519_PUB_BYTES), unb64(b.x25519, X25519_PUB_BYTES), unb64(b.mlkem, MLKEM_PUB_BYTES)]),
  );
  const digest = (await sha384(input)).subarray(0, 30);
  const groups: string[] = [];
  for (let g = 0; g < 12; g++) {
    let n = 0;
    for (let bit = g * 20; bit < g * 20 + 20; bit++) {
      n = n * 2 + ((digest[bit >> 3] >> (7 - (bit & 7))) & 1);
    }
    groups.push(String(n % 100000).padStart(5, '0'));
  }
  return groups.join(' ');
}
