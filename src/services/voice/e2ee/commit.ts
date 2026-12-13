// Commits: a signed set of wraps that starts an epoch (or shares an existing one). The signature
// covers a hash of every wrap, so the server cannot swap, add or drop wraps unnoticed.
import { signDevice } from './nativeDevice.ts';
import { ed25519 } from '@noble/curves/ed25519.js';
import { assertEpoch, b64, commitSigInput, compareIds, concat, unb64 } from './codec.ts';
import { ED25519_PUB_BYTES, SIG_BYTES } from './device.ts';
import { sha256 } from './primitives.ts';
import type { Bytes, Commit, Device, DeviceBundle, Scope, Wrap, WrapContext } from './types.ts';
import { unwrapSecret, wrapSecret } from './wrap.ts';

export interface CreateCommitInput {
  scope: Scope;
  channelId: string;
  epoch: number;
  secret: Uint8Array;
  sender: Device;
  /** Verified bundles. Duplicate deviceIds are wrapped once. */
  recipients: DeviceBundle[];
  createdAt?: number;
}

/** b64(SHA-256(eph ‖ kem ‖ iv ‖ ct)) of one wrap, as it appears in the signed pairs. */
export async function wrapHash(w: Wrap): Promise<string> {
  return b64(await sha256(concat(unb64(w.eph), unb64(w.kem), unb64(w.iv), unb64(w.ct))));
}

/** The signed `[[device, hash], ...]` list, sorted by device (code-unit order). */
export async function commitPairs(wraps: Wrap[]): Promise<[string, string][]> {
  const pairs = await Promise.all(wraps.map(async (w): Promise<[string, string]> => [w.device, await wrapHash(w)]));
  return pairs.sort((a, b) => compareIds(a[0], b[0]));
}

/** Alias of commitPairs, under the name the integration uses. */
export const pairsFor = commitPairs;

const ctxOf = (c: Pick<Commit, 'scope' | 'channelId' | 'epoch' | 'sender'>): WrapContext => ({
  scope: c.scope,
  channelId: c.channelId,
  epoch: c.epoch,
  senderDeviceId: c.sender,
});

export async function createCommit(input: CreateCommitInput): Promise<Commit> {
  const { scope, channelId, epoch, secret, sender } = input;
  assertEpoch(epoch);
  const createdAt = input.createdAt ?? Date.now();
  const unique = new Map<string, DeviceBundle>();
  for (const r of input.recipients) unique.set(r.deviceId, r);
  const recipients = [...unique.values()].sort((a, b) => compareIds(a.deviceId, b.deviceId));
  if (recipients.length === 0) throw new Error('commit needs at least one recipient');
  const ctx = ctxOf({ scope, channelId, epoch, sender: sender.bundle.deviceId });
  // Wraps are kept in device order, the same order as the signed pairs.
  const wraps = await Promise.all(recipients.map((r) => wrapSecret(secret, r, ctx)));
  const pairs = await commitPairs(wraps);
  const msg = commitSigInput(scope, channelId, epoch, ctx.senderDeviceId, createdAt, pairs);
  const sig = await signDevice(sender, msg);
  return { scope, channelId, epoch, sender: ctx.senderDeviceId, createdAt, pairs, wraps, sig };
}

/** A share is a commit for an existing epoch with a single wrap. */
export function createShare(input: Omit<CreateCommitInput, 'recipients'> & { recipient: DeviceBundle }): Promise<Commit> {
  const { recipient, ...rest } = input;
  return createCommit({ ...rest, recipients: [recipient] });
}

/**
 * Verifies the sender's signature. `senderBundle` must be a verified, pinned bundle (or the
 * server's history device, if the app trusts it); its deviceId must equal `commit.sender`.
 *
 * The signature covers `pairs`, the hashes of all wraps. A commit trimmed to one recipient's wrap
 * verifies via its `pairs`, and every wrap present must match its signed hash. A commit without
 * `pairs` (not per contract, tolerated) is checked against pairs recomputed from `wraps`, which
 * only works when no wrap was removed.
 */
export async function verifyCommit(commit: Commit, senderBundle: DeviceBundle): Promise<boolean> {
  try {
    if (commit.scope !== 'text' && commit.scope !== 'voice') return false;
    if (typeof commit.channelId !== 'string' || !commit.channelId) return false;
    assertEpoch(commit.epoch);
    if (!Number.isSafeInteger(commit.createdAt) || !Array.isArray(commit.wraps)) return false;
    if (commit.sender !== senderBundle.deviceId) return false;
    const computed = await commitPairs(commit.wraps);
    let pairs = computed;
    if ((commit.pairs as unknown) !== undefined) {
      pairs = commit.pairs;
      if (!Array.isArray(pairs) || !pairs.every((p) => Array.isArray(p) && p.length === 2 && typeof p[0] === 'string' && typeof p[1] === 'string')) {
        return false;
      }
      for (let i = 1; i < pairs.length; i++) if (compareIds(pairs[i - 1][0], pairs[i][0]) >= 0) return false;
      const signed = new Map(pairs);
      if (!computed.every(([device, hash]) => signed.get(device) === hash)) return false;
    }
    const msg = commitSigInput(commit.scope, commit.channelId, commit.epoch, commit.sender, commit.createdAt, pairs);
    return ed25519.verify(unb64(commit.sig, SIG_BYTES), msg, unb64(senderBundle.ed25519, ED25519_PUB_BYTES), { zip215: false });
  } catch {
    return false;
  }
}

/** Decrypts this device's wrap. Call verifyCommit first; this only checks the wrap itself. */
export async function openCommit(commit: Commit, me: Device): Promise<Bytes> {
  const wrap = commit.wraps.find((w) => w.device === me.bundle.deviceId);
  if (!wrap) throw new Error('no wrap for this device');
  return unwrapSecret(wrap, me, ctxOf(commit));
}
