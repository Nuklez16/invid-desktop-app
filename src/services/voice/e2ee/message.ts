// Sealed chat messages. AES-GCM under key(text) proves channel membership; the AAD pins the
// ciphertext to channel, epoch, author and device; the inner Ed25519 signature proves which
// device wrote it (any member holds key(text), so the AAD alone does not authenticate the author).
import { ed25519 } from '@noble/curves/ed25519.js';
import { assertEpoch, b64, fromUtf8, msgAad, msgSigInput, unb64, utf8 } from './codec.ts';
import { ED25519_PUB_BYTES, SIG_BYTES } from './device.ts';
import { aesDecrypt, aesEncrypt, asAesKey, randomBytes } from './primitives.ts';
import type { AttachmentKind, Device, DeviceBundle, SealedAttachment, Sealed } from './types.ts';

const IV_BYTES = 12;
const UID_BYTES = 16;
const KINDS: AttachmentKind[] = ['image', 'video', 'audio'];

export interface SealMessageInput {
  channelId: string;
  epoch: number;
  authorUserId: number;
  device: Device;
  /** key(text) of `epoch`, raw or as a CryptoKey. */
  textKey: CryptoKey | Uint8Array;
  body: string;
  attachments?: SealedAttachment[];
  /** Pass the original uid when sealing an edit; a fresh one is made otherwise. */
  uid?: string;
  sentAt?: number;
}

export interface OpenMessageInput {
  channelId: string;
  authorUserId: number;
  /** key(text) of `sealed.epoch`. */
  textKey: CryptoKey | Uint8Array;
  /** The pinned bundle of `sealed.device`; without it the signature counts as invalid. */
  senderBundle?: DeviceBundle;
}

export interface OpenedMessage {
  body: string;
  uid: string;
  sentAt: number;
  attachments: SealedAttachment[];
  /** True only if `sig` verifies against `senderBundle`, which is `sealed.device` of `authorUserId`. */
  signatureValid: boolean;
  epoch: number;
  device: string;
}

/** Copies attachment fields in the contract's key order so the signed JSON is predictable. */
function canonicalAttachment(a: SealedAttachment): SealedAttachment {
  return { id: a.id, key: a.key, iv: a.iv, name: a.name, type: a.type, kind: a.kind, size: a.size };
}

function checkAttachment(a: unknown): SealedAttachment {
  const x = a as SealedAttachment;
  if (!x || typeof x !== 'object') throw new Error('invalid attachment');
  if (typeof x.id !== 'string' || typeof x.name !== 'string' || typeof x.type !== 'string') throw new Error('invalid attachment');
  if (!KINDS.includes(x.kind) || !Number.isSafeInteger(x.size) || x.size < 0) throw new Error('invalid attachment');
  unb64(x.key, 32);
  unb64(x.iv, IV_BYTES);
  return canonicalAttachment(x);
}

export async function sealMessage(input: SealMessageInput): Promise<{ sealed: Sealed; uid: string }> {
  const { channelId, epoch, authorUserId, device, body } = input;
  assertEpoch(epoch);
  if (device.bundle.userId !== authorUserId) throw new Error('device belongs to another user');
  const uid = input.uid ?? b64(randomBytes(UID_BYTES));
  unb64(uid, UID_BYTES);
  const attachments = (input.attachments ?? []).map(checkAttachment);
  const sentAt = input.sentAt ?? Date.now();
  if (!Number.isSafeInteger(sentAt)) throw new Error('invalid sentAt');
  const sigInput = await msgSigInput(channelId, epoch, authorUserId, uid, body, attachments, sentAt);
  const sig = b64(ed25519.sign(sigInput, device.secrets.ed25519));
  const plaintext = utf8(JSON.stringify({ v: 1, uid, body, sentAt, attachments, sig }));
  const iv = randomBytes(IV_BYTES);
  const key = await asAesKey(input.textKey);
  const ct = await aesEncrypt(key, iv, plaintext, msgAad(channelId, epoch, authorUserId, device.bundle.deviceId));
  return { sealed: { epoch, device: device.bundle.deviceId, iv: b64(iv), ct: b64(ct) }, uid };
}

/** Throws if decryption fails (wrong key, channel, epoch, author or device; tampering) or the plaintext is malformed. */
export async function openMessage(sealed: Sealed, input: OpenMessageInput): Promise<OpenedMessage> {
  const { channelId, authorUserId, senderBundle } = input;
  assertEpoch(sealed.epoch);
  if (typeof sealed.device !== 'string') throw new Error('invalid sealed device');
  const key = await asAesKey(input.textKey);
  const aad = msgAad(channelId, sealed.epoch, authorUserId, sealed.device);
  const plain = await aesDecrypt(key, unb64(sealed.iv, IV_BYTES), unb64(sealed.ct), aad);
  const m = JSON.parse(fromUtf8(plain)) as Record<string, unknown>;
  if (m.v !== 1 || typeof m.uid !== 'string' || typeof m.body !== 'string' || !Number.isSafeInteger(m.sentAt)) {
    throw new Error('malformed message');
  }
  unb64(m.uid, UID_BYTES);
  const rawAttachments = m.attachments ?? [];
  if (!Array.isArray(rawAttachments)) throw new Error('malformed message');
  const attachments = rawAttachments.map(checkAttachment);

  let signatureValid = false;
  if (senderBundle && senderBundle.deviceId === sealed.device && senderBundle.userId === authorUserId && typeof m.sig === 'string') {
    try {
      // Signed over the attachments exactly as the sender serialised them.
      const msg = await msgSigInput(channelId, sealed.epoch, authorUserId, m.uid, m.body, rawAttachments, m.sentAt as number);
      signatureValid = ed25519.verify(unb64(m.sig, SIG_BYTES), msg, unb64(senderBundle.ed25519, ED25519_PUB_BYTES), { zip215: false });
    } catch {
      signatureValid = false;
    }
  }
  return { body: m.body, uid: m.uid, sentAt: m.sentAt as number, attachments, signatureValid, epoch: sealed.epoch, device: sealed.device };
}
