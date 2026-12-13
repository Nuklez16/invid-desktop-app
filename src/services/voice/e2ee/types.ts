// Wire and in-memory shapes for Invid E2EE v1 (docs/e2ee.md in the voice server).

/** Bytes backed by a plain ArrayBuffer, which is what WebCrypto's BufferSource accepts. */
export type Bytes = Uint8Array<ArrayBuffer>;

export type Scope = 'text' | 'voice';
export type Purpose = 'voice' | 'text' | 'files';

/** A device's public keys, signed by its own Ed25519 key. All binary fields are b64url. */
export interface DeviceBundle {
  v: 1;
  userId: number;
  deviceId: string;
  x25519: string;
  mlkem: string;
  ed25519: string;
  createdAt: number;
  sig: string;
}

/** Only browser previews and legacy migration use raw device keys. */
export interface DeviceSecrets {
  x25519: Bytes;
  /** ML-KEM-768 decapsulation key (2400 bytes). */
  mlkem: Bytes;
  /** Ed25519 32-byte seed. */
  ed25519: Bytes;
}

export type Device = { bundle: DeviceBundle } & (
  | { secrets: DeviceSecrets; credential?: never }
  | { credential: string; secrets?: never }
);

export interface WrapContext {
  /** `poke` wraps only ever seal a poke's note (poke.ts); commits stay text or voice. */
  scope: Scope | 'poke';
  channelId: string;
  epoch: number;
  senderDeviceId: string;
}

export interface Wrap {
  device: string;
  eph: string;
  kem: string;
  iv: string;
  ct: string;
}

export interface Commit {
  scope: Scope;
  channelId: string;
  epoch: number;
  sender: string;
  createdAt: number;
  /** Signed `[device, b64(SHA-256(eph ‖ kem ‖ iv ‖ ct))]` of every wrap, sorted by device. Kept
   *  when the server trims `wraps` to one recipient, so the signature can still be checked. */
  pairs: [string, string][];
  wraps: Wrap[];
  sig: string;
}

export interface Sealed {
  v?: 2;
  generation?: string;
  mls?: string;
  epoch: number;
  device: string;
  iv: string;
  ct: string;
}

export type AttachmentKind = 'image' | 'video' | 'audio';

/** Attachment metadata as carried inside a sealed message. `key`/`iv` are b64url. */
export interface SealedAttachment {
  id: string;
  key: string;
  iv: string;
  name: string;
  type: string;
  kind: AttachmentKind;
  size: number;
}

/** Channel file record sealed under key(files) (the plaintext also carries `sig`). `key`/`iv` are b64url. */
export interface FileRecord {
  name: string;
  type: string;
  key: string;
  iv: string;
}
