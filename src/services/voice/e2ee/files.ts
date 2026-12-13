// Attachments and channel files: each file gets its own random key, and channel-file metadata
// (name, type, key, IV), signed by the uploading device, is sealed under key(files) of the
// current text epoch.
import { signDevice } from './nativeDevice.ts';
import { ed25519 } from '@noble/curves/ed25519.js';
import { assertEpoch, b64, fileAad, fileSigInput, fromUtf8, unb64, utf8 } from './codec.ts';
import { ED25519_PUB_BYTES, SIG_BYTES } from './device.ts';
import { aesDecrypt, aesEncrypt, asAesKey, importAesKey, randomBytes } from './primitives.ts';
import type { Bytes, Device, DeviceBundle, FileRecord, Sealed } from './types.ts';

const IV_BYTES = 12;

/** Encrypts a whole file under a fresh 256-bit key. Put `key`/`iv` (b64) in the sealed message or file record. */
export async function encryptFile(bytes: Uint8Array): Promise<{ ciphertext: Bytes; key: Bytes; iv: Bytes }> {
  const key = randomBytes(32);
  const iv = randomBytes(IV_BYTES);
  const ciphertext = await aesEncrypt(await importAesKey(key), iv, bytes);
  return { ciphertext, key, iv };
}

/** Throws if the ciphertext was altered or the key/IV is wrong. Accepts raw bytes or b64 strings. */
export async function decryptFile(ciphertext: Uint8Array, key: Uint8Array | string, iv: Uint8Array | string): Promise<Bytes> {
  const k = typeof key === 'string' ? unb64(key, 32) : key;
  const i = typeof iv === 'string' ? unb64(iv, IV_BYTES) : iv;
  if (i.length !== IV_BYTES) throw new Error('IV must be 12 bytes');
  return aesDecrypt(await importAesKey(k), i, ciphertext);
}

export interface SealFileMetaInput {
  channelId: string;
  epoch: number;
  /** The uploading device: it signs the record. */
  device: Device;
  /** key(files) of `epoch`. */
  filesKey: CryptoKey | Uint8Array;
  record: FileRecord;
}

export interface OpenFileMetaInput {
  channelId: string;
  /** key(files) of `meta.epoch`. */
  filesKey: CryptoKey | Uint8Array;
  /** The pinned bundle of `meta.device`; without it the signature counts as invalid. */
  senderBundle?: DeviceBundle;
}

export interface OpenedFileMeta extends FileRecord {
  /** True only if `sig` verifies against `senderBundle`, which is `meta.device`. */
  signatureValid: boolean;
  epoch: number;
  device: string;
}

function checkRecord(r: unknown): FileRecord {
  const x = r as FileRecord;
  if (!x || typeof x !== 'object' || typeof x.name !== 'string' || typeof x.type !== 'string') throw new Error('malformed file record');
  unb64(x.key, 32);
  unb64(x.iv, IV_BYTES);
  return { name: x.name, type: x.type, key: x.key, iv: x.iv };
}

export async function sealFileMeta(input: SealFileMetaInput): Promise<Sealed> {
  const { channelId, epoch, device } = input;
  assertEpoch(epoch);
  const record = checkRecord(input.record);
  // The AES key proves channel membership only; the signature proves which device made the record.
  const sig = await signDevice(device, await fileSigInput(channelId, epoch, record));
  const iv = randomBytes(IV_BYTES);
  const aad = fileAad(channelId, epoch, device.bundle.deviceId);
  const ct = await aesEncrypt(await asAesKey(input.filesKey), iv, utf8(JSON.stringify({ ...record, sig })), aad);
  return { epoch, device: device.bundle.deviceId, iv: b64(iv), ct: b64(ct) };
}

/** Throws on a wrong key, channel, epoch or device, tampering, or a malformed record. */
export async function openFileMeta(meta: Sealed, input: OpenFileMetaInput): Promise<OpenedFileMeta> {
  const { channelId, senderBundle } = input;
  assertEpoch(meta.epoch);
  if (typeof meta.device !== 'string') throw new Error('invalid meta device');
  const aad = fileAad(channelId, meta.epoch, meta.device);
  const plain = await aesDecrypt(await asAesKey(input.filesKey), unb64(meta.iv, IV_BYTES), unb64(meta.ct), aad);
  const parsed = JSON.parse(fromUtf8(plain)) as Record<string, unknown>;
  const record = checkRecord(parsed);
  let signatureValid = false;
  if (senderBundle && senderBundle.deviceId === meta.device && typeof parsed.sig === 'string') {
    try {
      const msg = await fileSigInput(channelId, meta.epoch, record);
      signatureValid = ed25519.verify(unb64(parsed.sig, SIG_BYTES), msg, unb64(senderBundle.ed25519, ED25519_PUB_BYTES), { zip215: false });
    } catch {
      signatureValid = false;
    }
  }
  return { ...record, signatureValid, epoch: meta.epoch, device: meta.device };
}
