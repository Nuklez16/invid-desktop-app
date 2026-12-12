// Encoding helpers and the canonical byte strings that get signed, used as AAD or as HKDF info.
// Every builder here mirrors one formula in docs/e2ee.md; both sides must produce identical bytes.
import { sha256 } from './primitives.ts';
import type { Bytes, DeviceBundle, Purpose, Scope, WrapContext } from './types.ts';

const enc = new TextEncoder();
const dec = new TextDecoder('utf-8', { fatal: true });

export const utf8 = (s: string): Bytes => enc.encode(s) as Bytes;
export const fromUtf8 = (b: Uint8Array): string => dec.decode(b);

export function concat(...parts: Uint8Array[]): Bytes {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let o = 0;
  for (const p of parts) {
    out.set(p, o);
    o += p.length;
  }
  return out;
}

export function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let d = 0;
  for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i];
  return d === 0;
}

/** base64url without padding. */
export function b64(bytes: Uint8Array): string {
  let bin = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

const B64URL = /^[A-Za-z0-9_-]*$/;

/**
 * Strict base64url decode: rejects padding, foreign characters and non-canonical trailing bits,
 * so one byte string has exactly one textual form (signed inputs contain the b64 text).
 */
export function unb64(s: string, expectedLength?: number): Bytes {
  if (typeof s !== 'string' || !B64URL.test(s) || s.length % 4 === 1) throw new Error('invalid base64url');
  const bin = atob(s.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (s.length % 4)) % 4));
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  if (b64(out) !== s) throw new Error('non-canonical base64url');
  if (expectedLength !== undefined && out.length !== expectedLength) {
    throw new Error(`expected ${expectedLength} bytes, got ${out.length}`);
  }
  return out;
}

/** Ordinal (UTF-16 code unit) comparison, used for every "sorted by deviceId" in the contract. */
export const compareIds = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

// --- Canonical inputs ---

export function deviceSigInput(b: Omit<DeviceBundle, 'sig'>): Bytes {
  return concat(
    utf8('invid-e2ee-device-v1\n'),
    utf8(JSON.stringify([b.v, b.userId, b.deviceId, b.x25519, b.mlkem, b.ed25519, b.createdAt])),
  );
}

export function wrapCtx(ctx: WrapContext, recipientDeviceId: string, eph: Uint8Array, kem: Uint8Array): Bytes {
  const head = JSON.stringify([ctx.scope, ctx.channelId, ctx.epoch, ctx.senderDeviceId, recipientDeviceId]);
  return concat(utf8('invid-e2ee-wrap-v1\0' + head), eph, kem);
}

export function commitSigInput(
  scope: Scope,
  channelId: string,
  epoch: number,
  sender: string,
  createdAt: number,
  pairs: [string, string][],
): Bytes {
  return concat(
    utf8('invid-e2ee-commit-v1\n'),
    utf8(JSON.stringify([scope, channelId, epoch, sender, createdAt, pairs])),
  );
}

export function keyInfo(purpose: Purpose, channelId: string, epoch: number): Bytes {
  return utf8('invid-e2ee-v1 ' + purpose + '\0' + channelId + '\0' + epoch);
}

export function msgAad(channelId: string, epoch: number, authorUserId: number, device: string): Bytes {
  return utf8('invid-e2ee-msg-v1\0' + channelId + '\0' + epoch + '\0' + authorUserId + '\0' + device);
}

/**
 * `attachments` (and `mentions`) must be passed exactly as they appear in the plaintext JSON
 * (same key order). Plaintext v1 has no `mentions` and signs `[body, attachments, sentAt]`;
 * v2 signs `[body, attachments, sentAt, mentions]`.
 */
export async function msgSigInput(
  channelId: string,
  epoch: number,
  authorUserId: number,
  uid: string,
  body: string,
  attachments: unknown[],
  sentAt: number,
  mentions?: unknown,
): Promise<Bytes> {
  const signed = mentions === undefined ? [body, attachments, sentAt] : [body, attachments, sentAt, mentions];
  const digest = await sha256(utf8(JSON.stringify(signed)));
  return concat(utf8('invid-e2ee-msg-sig-v1\0' + channelId + '\0' + epoch + '\0' + authorUserId + '\0' + uid + '\0'), digest);
}

export async function fileSigInput(channelId: string, epoch: number, r: { name: string; type: string; key: string; iv: string }): Promise<Bytes> {
  const digest = await sha256(utf8(JSON.stringify([r.name, r.type, r.key, r.iv])));
  return concat(utf8('invid-e2ee-file-sig-v1\0' + channelId + '\0' + epoch + '\0'), digest);
}

export function fileAad(channelId: string, epoch: number, device: string): Bytes {
  return utf8('invid-e2ee-file-v1\0' + channelId + '\0' + epoch + '\0' + device);
}

/** Epochs are positive safe integers starting at 1. */
export function assertEpoch(epoch: unknown): asserts epoch is number {
  if (!Number.isSafeInteger(epoch) || (epoch as number) < 1) throw new Error('invalid epoch');
}
