// Per-purpose keys derived from an epoch secret. The info string binds purpose, channel and
// epoch, so a key for one never works for another.
import { assertEpoch, keyInfo } from './codec.ts';
import { hkdf384, importAesKey, randomBytes } from './primitives.ts';
import type { Bytes, Purpose } from './types.ts';
import { SECRET_BYTES } from './wrap.ts';

export function newEpochSecret(): Bytes {
  return randomBytes(SECRET_BYTES);
}

/** Raw 32-byte key, e.g. for LiveKit's frame-encryption key provider. */
export async function deriveKey(secret: Uint8Array, purpose: Purpose, channelId: string, epoch: number): Promise<Bytes> {
  if (secret.length !== SECRET_BYTES) throw new Error('epoch secret must be 32 bytes');
  if (purpose !== 'voice' && purpose !== 'text' && purpose !== 'files') throw new Error('invalid purpose');
  assertEpoch(epoch);
  return hkdf384(secret, keyInfo(purpose, channelId, epoch));
}

/** The same key as a non-extractable AES-256-GCM CryptoKey, for messages and file records. */
export async function deriveAesKey(secret: Uint8Array, purpose: Purpose, channelId: string, epoch: number): Promise<CryptoKey> {
  const raw = await deriveKey(secret, purpose, channelId, epoch);
  const key = await importAesKey(raw);
  raw.fill(0);
  return key;
}
