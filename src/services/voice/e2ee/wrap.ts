// Hybrid (X25519 + ML-KEM-768) wrapping of a 32-byte secret for one device. The key comes from
// HKDF over both shared secrets, so an attacker has to break both to recover the secret.
import { wrappingKey } from './nativeDevice.ts';
import { x25519 } from '@noble/curves/ed25519.js';
import { ml_kem768 } from '@noble/post-quantum/ml-kem.js';
import { assertEpoch, b64, concat, unb64, wrapCtx } from './codec.ts';
import { MLKEM_CT_BYTES, MLKEM_PUB_BYTES, X25519_PUB_BYTES } from './device.ts';
import { aesDecrypt, aesEncrypt, hkdf384, importAesKey, randomBytes } from './primitives.ts';
import type { Bytes, Device, DeviceBundle, Wrap, WrapContext } from './types.ts';

export const SECRET_BYTES = 32;
const IV_BYTES = 12;

function checkCtx(ctx: WrapContext): void {
  if (ctx.scope !== 'text' && ctx.scope !== 'voice' && ctx.scope !== 'poke') throw new Error('invalid scope');
  if (typeof ctx.channelId !== 'string' || !ctx.channelId) throw new Error('invalid channelId');
  assertEpoch(ctx.epoch);
  if (typeof ctx.senderDeviceId !== 'string' || !ctx.senderDeviceId) throw new Error('invalid sender device');
}

/** The recipient bundle should already have passed verifyBundle. */
export async function wrapSecret(secret: Uint8Array, recipient: DeviceBundle, ctx: WrapContext): Promise<Wrap> {
  if (secret.length !== SECRET_BYTES) throw new Error('secret must be 32 bytes');
  checkCtx(ctx);
  const eph = x25519.keygen();
  const ss1 = x25519.getSharedSecret(eph.secretKey, unb64(recipient.x25519, X25519_PUB_BYTES));
  const { cipherText: kem, sharedSecret: ss2 } = ml_kem768.encapsulate(unb64(recipient.mlkem, MLKEM_PUB_BYTES));
  const info = wrapCtx(ctx, recipient.deviceId, eph.publicKey, kem);
  const k = await importAesKey(await hkdf384(concat(ss1, ss2), info));
  const iv = randomBytes(IV_BYTES);
  const ct = await aesEncrypt(k, iv, secret, info);
  ss1.fill(0);
  ss2.fill(0);
  eph.secretKey.fill(0);
  return { device: recipient.deviceId, eph: b64(eph.publicKey), kem: b64(kem), iv: b64(iv), ct: b64(ct) };
}

/** Throws if the wrap is not for this device, or if anything (eph, kem, iv, ct, ctx) was altered. */
export async function unwrapSecret(wrap: Wrap, me: Device, ctx: WrapContext): Promise<Bytes> {
  checkCtx(ctx);
  if (wrap.device !== me.bundle.deviceId) throw new Error('wrap is for another device');
  const eph = unb64(wrap.eph, X25519_PUB_BYTES);
  const kem = unb64(wrap.kem, MLKEM_CT_BYTES);
  const iv = unb64(wrap.iv, IV_BYTES);
  const ct = unb64(wrap.ct, SECRET_BYTES + 16);
  const info = wrapCtx(ctx, me.bundle.deviceId, eph, kem);
  if (!me.secrets) {
    const key = await wrappingKey(me, info);
    try {
      return await aesDecrypt(await importAesKey(key), iv, ct, info);
    } finally {
      key.fill(0);
    }
  }
  const ss1 = x25519.getSharedSecret(me.secrets.x25519, eph);
  // ML-KEM decapsulation never fails outright (implicit rejection): a bad kem yields a random
  // secret, and the GCM tag check below is what rejects it.
  const ss2 = ml_kem768.decapsulate(kem, me.secrets.mlkem);
  const k = await importAesKey(await hkdf384(concat(ss1, ss2), info));
  ss1.fill(0);
  ss2.fill(0);
  return aesDecrypt(k, iv, ct, info);
}
