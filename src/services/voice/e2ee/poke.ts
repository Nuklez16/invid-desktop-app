// Pokes: a short note from one person to another, sealed to the recipient's devices (docs/e2ee.md,
// Pokes). A fresh 32-byte secret is wrapped (hybrid, scope `poke`) for each of their devices; the
// note is AES-GCM under a key derived from it, with the outside (who, to whom, device, time) as AAD.
// Inside, an Ed25519 signature by the sender's device proves who wrote it, as with messages.
import { signDevice } from './nativeDevice.ts';
import { ed25519 } from '@noble/curves/ed25519.js';
import { b64, concat, fromUtf8, unb64, utf8 } from './codec.ts';
import { ED25519_PUB_BYTES, SIG_BYTES } from './device.ts';
import { aesDecrypt, aesEncrypt, hkdf384, importAesKey, randomBytes } from './primitives.ts';
import type { Device, DeviceBundle, Wrap } from './types.ts';
import { unwrapSecret, wrapSecret } from './wrap.ts';

/** The longest note, in characters, as in TeamSpeak. */
export const POKE_TEXT_MAX = 100;
const IV_BYTES = 12;

export interface SealedPoke {
  v: 1;
  /** Sender's and recipient's user ids. */
  from: number;
  to: number;
  /** The sender's device that sealed and signed it. */
  device: string;
  sentAt: number;
  /** The secret, wrapped for each of the recipient's devices. */
  wraps: Wrap[];
  iv: string;
  ct: string;
}

export interface SealPokeInput {
  text: string;
  device: Device;
  to: number;
  /** The recipient's devices; the note is readable on these only. */
  recipients: DeviceBundle[];
  sentAt?: number;
}

export interface OpenPokeInput {
  me: Device;
  /** The pinned bundle of `sealed.device`; the note is refused unless it is the sender's and the signature holds. */
  senderBundle: DeviceBundle | undefined;
}

const context = (to: number, senderDeviceId: string) => ({ scope: 'poke' as const, channelId: `poke:${to}`, epoch: 1, senderDeviceId });
const aad = (p: Pick<SealedPoke, 'from' | 'to' | 'device' | 'sentAt'>) => utf8(`invid-e2ee-poke-v1\0${JSON.stringify([p.from, p.to, p.device, p.sentAt])}`);
const sigInput = (p: Pick<SealedPoke, 'from' | 'to' | 'device' | 'sentAt'>, text: string) => concat(aad(p), utf8('\0' + JSON.stringify([text])));
const noteKey = async (secret: Uint8Array) => importAesKey(await hkdf384(secret, utf8('invid-e2ee-poke-v1 note')));

export async function sealPoke(input: SealPokeInput): Promise<SealedPoke> {
  const { text, device, to } = input;
  if (typeof text !== 'string' || !text.trim() || [...text].length > POKE_TEXT_MAX) throw new Error(`a poke's note is 1 to ${POKE_TEXT_MAX} characters`);
  const recipients = input.recipients.filter((bundle) => bundle.userId === to);
  if (!recipients.length) throw new Error('the recipient has no devices to seal for');
  const sentAt = input.sentAt ?? Date.now();
  const outside = { from: device.bundle.userId, to, device: device.bundle.deviceId, sentAt };
  const secret = randomBytes(32);
  const wraps = await Promise.all(recipients.map((bundle) => wrapSecret(secret, bundle, context(to, outside.device))));
  const sig = await signDevice(device, sigInput(outside, text));
  const iv = randomBytes(IV_BYTES);
  const ct = await aesEncrypt(await noteKey(secret), iv, utf8(JSON.stringify({ text, sig })), aad(outside));
  secret.fill(0);
  return { v: 1, ...outside, wraps, iv: b64(iv), ct: b64(ct) };
}

/** The note, or a throw if it isn't for this device, was altered, or isn't signed by the sender's pinned device. */
export async function openPoke(sealed: SealedPoke, input: OpenPokeInput): Promise<{ text: string; sentAt: number }> {
  const { me, senderBundle } = input;
  if (!sealed || sealed.v !== 1 || sealed.to !== me.bundle.userId || !Number.isSafeInteger(sealed.from) || !Number.isSafeInteger(sealed.sentAt)) {
    throw new Error('malformed poke');
  }
  const wrap = Array.isArray(sealed.wraps) ? sealed.wraps.find((one) => one?.device === me.bundle.deviceId) : undefined;
  if (!wrap) throw new Error('poke not sealed for this device');
  const secret = await unwrapSecret(wrap, me, context(sealed.to, sealed.device));
  const plain = await aesDecrypt(await noteKey(secret), unb64(sealed.iv, IV_BYTES), unb64(sealed.ct), aad(sealed));
  secret.fill(0);
  const note = JSON.parse(fromUtf8(plain)) as { text?: unknown; sig?: unknown };
  if (typeof note.text !== 'string' || typeof note.sig !== 'string' || [...note.text].length > POKE_TEXT_MAX) throw new Error('malformed poke');
  if (!senderBundle || senderBundle.deviceId !== sealed.device || senderBundle.userId !== sealed.from) throw new Error('unknown sender device');
  const valid = ed25519.verify(unb64(note.sig, SIG_BYTES), sigInput(sealed, note.text), unb64(senderBundle.ed25519, ED25519_PUB_BYTES), { zip215: false });
  if (!valid) throw new Error('bad poke signature');
  return { text: note.text, sentAt: sealed.sentAt };
}
