// Sealed chat messages. AES-GCM under key(text) proves channel membership; the AAD pins the
// ciphertext to channel, epoch, author and device; the inner Ed25519 signature proves which
// device wrote it (any member holds key(text), so the AAD alone does not authenticate the author).
// Plaintext v1 has no mentions; v2 (community.md section 4) adds `mentions` inside the signature.
import { signDevice } from './nativeDevice.ts';
import { ed25519 } from '@noble/curves/ed25519.js';
import { assertEpoch, b64, bytesEqual, fromUtf8, msgAad, msgSigInput, unb64, utf8 } from './codec.ts';
import { ED25519_PUB_BYTES, SIG_BYTES } from './device.ts';
import { aesDecrypt, aesEncrypt, asAesKey, randomBytes, sha384 } from './primitives.ts';
import type { AttachmentKind, Device, DeviceBundle, SealedAttachment, Sealed } from './types.ts';

const IV_BYTES = 12;
const UID_BYTES = 16;
const KINDS: AttachmentKind[] = ['image', 'video', 'audio'];

/** Who a message mentions, as sent beside it to the server and sealed inside it (plaintext v2). */
export interface MessageMentions {
  users: number[];
  roles: string[];
  everyone: boolean;
  here: boolean;
}

export interface SealMessageInput {
  live?: (body: string) => Promise<{ generation: string; mls: string }>;
  channelId: string;
  epoch: number;
  authorUserId: number;
  device: Device;
  /** key(text) of `epoch`, raw or as a CryptoKey. */
  textKey: CryptoKey | Uint8Array;
  body: string;
  attachments?: SealedAttachment[];
  /** When given (even empty), the plaintext is v2 and the signature covers it; omitted, v1 as before. */
  mentions?: MessageMentions;
  /** Pass the original uid when sealing an edit; a fresh one is made otherwise. */
  uid?: string;
  sentAt?: number;
}

export interface OpenMessageInput {
  liveDigest?: Uint8Array;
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
  /** The sealed mentions of a v2 message (covered by the signature); undefined for v1. */
  mentions?: MessageMentions;
  /** Plaintext version: 1, or 2 when it carries mentions. */
  v: 1 | 2;
  /** True only if `sig` verifies against `senderBundle`, which is `sealed.device` of `authorUserId`. */
  signatureValid: boolean;
  epoch: number;
  device: string;
}

/** Copies attachment fields in the contract's key order so the signed JSON is predictable. */
function canonicalAttachment(a: SealedAttachment): SealedAttachment {
  return { id: a.id, key: a.key, iv: a.iv, name: a.name, type: a.type, kind: a.kind, size: a.size };
}

/** Copies and checks mentions in the contract's key order so the signed JSON is predictable. */
function checkMentions(m: unknown): MessageMentions {
  const x = m as MessageMentions;
  if (!x || typeof x !== 'object' || Array.isArray(x)) throw new Error('invalid mentions');
  if (!Array.isArray(x.users) || !x.users.every((id) => Number.isSafeInteger(id) && id > 0)) throw new Error('invalid mentions');
  if (!Array.isArray(x.roles) || !x.roles.every((id) => typeof id === 'string' && id.length > 0)) throw new Error('invalid mentions');
  if (typeof x.everyone !== 'boolean' || typeof x.here !== 'boolean') throw new Error('invalid mentions');
  return { users: [...x.users], roles: [...x.roles], everyone: x.everyone, here: x.here };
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

function archiveAad(channelId: string, author: number, sealed: Pick<Sealed, "epoch" | "device" | "v" | "generation" | "mls">): Uint8Array<ArrayBuffer> {
  if (sealed.v === undefined && sealed.mls === undefined && sealed.generation === undefined) {
    return msgAad(channelId, sealed.epoch, author, sealed.device);
  }
  if (sealed.v !== 2 || !sealed.generation || !sealed.mls) throw new Error("invalid archive version");
  return utf8(JSON.stringify(["invid-archive-v2", channelId, sealed.epoch, author, sealed.device, sealed.generation, sealed.mls]));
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
  const mentions = input.mentions === undefined ? undefined : checkMentions(input.mentions);
  const sigInput = await msgSigInput(channelId, epoch, authorUserId, uid, body, attachments, sentAt, mentions);
  const sig = await signDevice(device, sigInput);
  const plaintext = utf8(JSON.stringify(
    mentions ? { v: 2, uid, body, sentAt, attachments, mentions, sig } : { v: 1, uid, body, sentAt, attachments, sig },
  ));
  const iv = randomBytes(IV_BYTES);
  const key = await asAesKey(input.textKey);
  const live = input.live ? { v: 2 as const, ...await input.live(b64(plaintext)) } : {};
  const header = { epoch, device: device.bundle.deviceId, ...live };
  const ct = await aesEncrypt(key, iv, plaintext, archiveAad(channelId, authorUserId, header));
  return { sealed: { ...header, iv: b64(iv), ct: b64(ct) }, uid };
}

/** Throws if decryption fails (wrong key, channel, epoch, author or device; tampering) or the plaintext is malformed. */
export async function openMessage(sealed: Sealed, input: OpenMessageInput): Promise<OpenedMessage> {
  const { channelId, authorUserId, senderBundle } = input;
  assertEpoch(sealed.epoch);
  if (typeof sealed.device !== 'string') throw new Error('invalid sealed device');
  const key = await asAesKey(input.textKey);
  const aad = archiveAad(channelId, authorUserId, sealed);
  const plain = await aesDecrypt(key, unb64(sealed.iv, IV_BYTES), unb64(sealed.ct), aad);
  let m: Record<string, unknown>;
  try {
    if (input.liveDigest && !bytesEqual(await sha384(plain), input.liveDigest)) throw new Error("live message and archive differ");
    m = JSON.parse(fromUtf8(plain)) as Record<string, unknown>;
  } finally {
    plain.fill(0);
  }
  if ((m.v !== 1 && m.v !== 2) || typeof m.uid !== 'string' || typeof m.body !== 'string' || !Number.isSafeInteger(m.sentAt)) {
    throw new Error('malformed message');
  }
  unb64(m.uid, UID_BYTES);
  const rawAttachments = m.attachments ?? [];
  if (!Array.isArray(rawAttachments)) throw new Error('malformed message');
  const attachments = rawAttachments.map(checkAttachment);
  // v1 never carries mentions (any stray field is ignored); v2 must.
  const rawMentions = m.v === 2 ? m.mentions : undefined;
  if (m.v === 2 && rawMentions === undefined) throw new Error('malformed message');
  const mentions = rawMentions === undefined ? undefined : checkMentions(rawMentions);

  let signatureValid = false;
  if (senderBundle && senderBundle.deviceId === sealed.device && senderBundle.userId === authorUserId && typeof m.sig === 'string') {
    try {
      // Signed over the attachments and mentions exactly as the sender serialised them.
      const msg = await msgSigInput(channelId, sealed.epoch, authorUserId, m.uid, m.body, rawAttachments, m.sentAt as number, rawMentions);
      signatureValid = ed25519.verify(unb64(m.sig, SIG_BYTES), msg, unb64(senderBundle.ed25519, ED25519_PUB_BYTES), { zip215: false });
    } catch {
      signatureValid = false;
    }
  }
  return {
    body: m.body,
    uid: m.uid,
    sentAt: m.sentAt as number,
    attachments,
    ...(mentions ? { mentions } : {}),
    v: m.v as 1 | 2,
    signatureValid,
    epoch: sealed.epoch,
    device: sealed.device,
  };
}
