// Thin WebCrypto wrappers. AES-GCM, HKDF and SHA go through crypto.subtle so they are
// hardware accelerated; noble is only used for the curves and ML-KEM.
import type { Bytes } from './types.ts';

const subtle = () => globalThis.crypto.subtle;
const EMPTY = new Uint8Array(0);

/** Copies into a fresh ArrayBuffer-backed array when needed, so WebCrypto's types accept it. */
export function own(b: Uint8Array): Bytes {
  return b.buffer instanceof ArrayBuffer ? (b as Bytes) : new Uint8Array(b);
}

export function randomBytes(n: number): Bytes {
  return globalThis.crypto.getRandomValues(new Uint8Array(n));
}

export async function sha256(data: Uint8Array): Promise<Bytes> {
  return new Uint8Array(await subtle().digest('SHA-256', own(data)));
}

export async function sha384(data: Uint8Array): Promise<Bytes> {
  return new Uint8Array(await subtle().digest('SHA-384', own(data)));
}

async function hmac384(key: Uint8Array, data: Uint8Array): Promise<Bytes> {
  const k = await subtle().importKey('raw', own(key), { name: 'HMAC', hash: 'SHA-384' }, false, ['sign']);
  return new Uint8Array(await subtle().sign('HMAC', k, own(data)));
}

/**
 * HKDF-SHA-384 (RFC 5869) with an empty salt, as every derivation in the contract uses.
 *
 * Built from WebCrypto HMAC rather than WebCrypto's HKDF because the wrap derivation's info
 * contains the 1088-byte ML-KEM ciphertext, and some engines (Node/OpenSSL 3) refuse HKDF info
 * longer than 1024 bytes. The output is identical to native HKDF. An empty salt means HashLen
 * zero bytes (RFC 5869 §2.2), which is also what HMAC does with an empty key.
 */
export async function hkdf384(ikm: Uint8Array, info: Uint8Array, length = 32): Promise<Bytes> {
  if (length < 1 || length > 255 * 48) throw new Error('invalid HKDF length');
  const prk = await hmac384(new Uint8Array(48), ikm);
  const out = new Uint8Array(length);
  let t: Uint8Array = EMPTY;
  for (let i = 1, o = 0; o < length; i++) {
    const block = new Uint8Array(t.length + info.length + 1);
    block.set(t);
    block.set(info, t.length);
    block[block.length - 1] = i;
    t = await hmac384(prk, block);
    out.set(t.subarray(0, length - o), o);
    o += t.length;
  }
  prk.fill(0);
  return out;
}

export function importAesKey(raw: Uint8Array, extractable = false): Promise<CryptoKey> {
  if (raw.length !== 32) throw new Error('AES-256 key must be 32 bytes');
  return subtle().importKey('raw', own(raw), { name: 'AES-GCM' }, extractable, ['encrypt', 'decrypt']);
}

export async function aesEncrypt(key: CryptoKey, iv: Uint8Array, plaintext: Uint8Array, aad?: Uint8Array): Promise<Bytes> {
  const params: AesGcmParams = { name: 'AES-GCM', iv: own(iv) };
  if (aad) params.additionalData = own(aad);
  return new Uint8Array(await subtle().encrypt(params, key, own(plaintext)));
}

/** Throws on a wrong key, IV, AAD or any tampering (GCM tag check). */
export async function aesDecrypt(key: CryptoKey, iv: Uint8Array, ciphertext: Uint8Array, aad?: Uint8Array): Promise<Bytes> {
  const params: AesGcmParams = { name: 'AES-GCM', iv: own(iv) };
  if (aad) params.additionalData = own(aad);
  return new Uint8Array(await subtle().decrypt(params, key, own(ciphertext)));
}

/** Accepts a raw key or an already imported CryptoKey. */
export async function asAesKey(key: CryptoKey | Uint8Array): Promise<CryptoKey> {
  return key instanceof Uint8Array ? importAesKey(key) : key;
}
