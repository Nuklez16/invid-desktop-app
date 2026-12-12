// Invid E2EE v1 cryptographic core. See docs/e2ee.md in the voice server for the contract.
export type * from './types.ts';
export { b64, unb64, utf8, fromUtf8, concat, bytesEqual } from './codec.ts';
export {
  createDevice,
  signBundle,
  verifyBundle,
  sameDeviceKeys,
  securityCode,
  MLKEM_PUB_BYTES,
  MLKEM_CT_BYTES,
} from './device.ts';
export { wrapSecret, unwrapSecret, SECRET_BYTES } from './wrap.ts';
export { createCommit, createShare, verifyCommit, openCommit, commitPairs, pairsFor, wrapHash } from './commit.ts';
export type { CreateCommitInput } from './commit.ts';
export { deriveKey, deriveAesKey, newEpochSecret } from './keys.ts';
export { sealMessage, openMessage } from './message.ts';
export type { SealMessageInput, OpenMessageInput, OpenedMessage, MessageMentions } from './message.ts';
export { encryptFile, decryptFile, sealFileMeta, openFileMeta } from './files.ts';
export type { SealFileMetaInput, OpenFileMetaInput, OpenedFileMeta } from './files.ts';
export { E2eeStore, indexedDbBackend, memoryBackend, serverKeyOf, accountKeyOf } from './store.ts';
export type { KvBackend, PinResult, StoreName } from './store.ts';
export { sealPoke, openPoke, POKE_TEXT_MAX } from './poke.ts';
export type { SealedPoke, SealPokeInput, OpenPokeInput } from './poke.ts';
