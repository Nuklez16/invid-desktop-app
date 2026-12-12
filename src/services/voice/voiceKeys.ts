// The channel's voice key as LiveKit's frame encryption uses it. The keys
// come from the channel's voice epochs (services/voice/keys.ts); until the
// first one is in place nothing is sent (media.ts keeps the microphone shut).

import type { BaseKeyProvider } from "livekit-client";

/** LiveKit's key provider, given the channel's voice keys by epoch. */
export interface VoiceKeyProvider extends BaseKeyProvider {
  use(key: Uint8Array, index: number): Promise<void>;
}

export function voiceKeyProvider(Base: typeof BaseKeyProvider): VoiceKeyProvider {
  return new (class extends Base {
    constructor() {
      // One key for everyone in the channel, never ratcheted: a new epoch replaces it.
      super({ sharedKey: true, ratchetWindowSize: 0, failureTolerance: -1, keySize: 256 });
    }

    async use(key: Uint8Array, index: number): Promise<void> {
      // LiveKit derives its AES-256-GCM frame key from this with HKDF.
      const material = await crypto.subtle.importKey("raw", key as Uint8Array<ArrayBuffer>, "HKDF", false, ["deriveBits", "deriveKey"]);
      this.onSetEncryptionKey(material, undefined, index);
    }
  })();
}

/**
 * The key state of one room: its provider, a key that came before the
 * provider existed, and whether any key is in place yet.
 */
export class VoiceKeys {
  private provider?: VoiceKeyProvider;
  /** The newest voice key, kept until the key provider exists. */
  private pending?: { key: Uint8Array; index: number };
  private securedNow = false;

  /** `secured` is told when the first key is in place, and when keys are dropped. */
  constructor(private readonly secured: (on: boolean) => void) {}

  get isSecured(): boolean {
    return this.securedNow;
  }

  /** A provider for a new room. Keys that came before it wait for `applyPending`. */
  create(Base: typeof BaseKeyProvider): VoiceKeyProvider {
    this.provider = voiceKeyProvider(Base);
    return this.provider;
  }

  /** Puts a key that came before the room had its provider in place. Resolves whether it newly secured the room. */
  async applyPending(): Promise<boolean> {
    const pending = this.pending;
    this.pending = undefined;
    return pending ? this.set(pending.key, pending.index) : false;
  }

  /** Uses a voice epoch's key from now on. Resolves whether it is the first, so the microphone may open. */
  async set(key: Uint8Array, index: number): Promise<boolean> {
    const provider = this.provider;
    if (!provider) {
      this.pending = { key, index };
      return false;
    }
    await provider.use(key, index);
    if (this.securedNow || this.provider !== provider) return false;
    this.securedNow = true;
    this.secured(true);
    return true;
  }

  /** Forgets the room's keys. */
  clear(): void {
    this.provider = undefined;
    this.pending = undefined;
    if (this.securedNow) {
      this.securedNow = false;
      this.secured(false);
    }
  }
}
