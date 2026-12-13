// Local persistence: this device's keys (per server), epoch secrets and pinned devices. Values are
// sealed with AES-256-GCM under a non-extractable CryptoKey kept in the same database, so raw keys
// never sit in storage as plain bytes. The slot name is the AAD, so records cannot be swapped.
import { b64, fromUtf8, unb64, utf8 } from './codec.ts';
import { nativeKeys, protectedDevice } from './nativeDevice.ts';
import { createDevice, sameDeviceKeys, verifyBundle } from './device.ts';
import { aesDecrypt, aesEncrypt, randomBytes } from './primitives.ts';
import type { Bytes, Device, DeviceBundle, Scope } from './types.ts';

export type StoreName = 'meta' | 'devices' | 'epochs' | 'pins';
const STORES: StoreName[] = ['meta', 'devices', 'epochs', 'pins'];

/** Minimal key-value interface so tests can run without IndexedDB. Values must be structured-cloneable. */
export interface KvBackend {
  get(store: StoreName, key: string): Promise<unknown>;
  put(store: StoreName, key: string, value: unknown): Promise<void>;
  /** Stores `value` unless the key exists; returns whichever value is now stored. */
  putIfAbsent(store: StoreName, key: string, value: unknown): Promise<unknown>;
  delete(store: StoreName, key: string): Promise<void>;
  keys(store: StoreName, prefix: string): Promise<string[]>;
}

/** "host:port" of a server, the key pins are stored under. */
export const serverKeyOf = (host: string, port: number | string): string => `${host}:${port}`;

/**
 * One account on one server, the key this computer's device and the epoch
 * secrets it was given are stored under: two accounts on the same computer
 * get a device each and never read each other's keys.
 */
export const accountKeyOf = (server: string, userId: number): string => `${server}\0${userId}`;

// --- IndexedDB backend ---

const req = <T>(r: IDBRequest<T>): Promise<T> =>
  new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });

const done = (tx: IDBTransaction): Promise<void> =>
  new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error ?? new Error('transaction aborted'));
  });

export function indexedDbBackend(name = 'invid-e2ee', factory: IDBFactory = globalThis.indexedDB): KvBackend {
  let dbp: Promise<IDBDatabase> | undefined;
  const db = () =>
    (dbp ??= new Promise((resolve, reject) => {
      const open = factory.open(name, 1);
      open.onupgradeneeded = () => {
        for (const s of STORES) if (!open.result.objectStoreNames.contains(s)) open.result.createObjectStore(s);
      };
      open.onsuccess = () => resolve(open.result);
      open.onerror = () => reject(open.error);
    }));

  return {
    async get(store, key) {
      return req((await db()).transaction(store, 'readonly').objectStore(store).get(key));
    },
    async put(store, key, value) {
      const tx = (await db()).transaction(store, 'readwrite');
      tx.objectStore(store).put(value, key);
      await done(tx);
    },
    async putIfAbsent(store, key, value) {
      // Read and write in one transaction so two windows cannot both create the value.
      const tx = (await db()).transaction(store, 'readwrite');
      const os = tx.objectStore(store);
      let result: unknown = value;
      const get = os.get(key);
      get.onsuccess = () => {
        if (get.result !== undefined) result = get.result;
        else os.put(value, key);
      };
      await done(tx);
      return result;
    },
    async delete(store, key) {
      const tx = (await db()).transaction(store, 'readwrite');
      tx.objectStore(store).delete(key);
      await done(tx);
    },
    async keys(store, prefix) {
      const range = IDBKeyRange.bound(prefix, prefix + '￿');
      const keys = await req((await db()).transaction(store, 'readonly').objectStore(store).getAllKeys(range));
      return keys.map(String);
    },
  };
}

// --- In-memory backend (tests, or a browser without IndexedDB) ---

export function memoryBackend(): KvBackend {
  const maps = new Map<StoreName, Map<string, unknown>>(STORES.map((s) => [s, new Map()]));
  const m = (s: StoreName) => maps.get(s)!;
  return {
    async get(s, k) {
      return m(s).get(k);
    },
    async put(s, k, v) {
      m(s).set(k, v);
    },
    async putIfAbsent(s, k, v) {
      if (!m(s).has(k)) m(s).set(k, v);
      return m(s).get(k);
    },
    async delete(s, k) {
      m(s).delete(k);
    },
    async keys(s, prefix) {
      return [...m(s).keys()].filter((k) => k.startsWith(prefix)).sort();
    },
  };
}

// --- Encrypted store ---

interface SealedValue {
  iv: Uint8Array;
  ct: Uint8Array;
}

interface StoredDevice {
  bundle: DeviceBundle;
  secrets: { x25519: string; mlkem: string; ed25519: string };
}

export interface PinResult {
  /** Devices pinned by this call (first sight of the person, or a new device of someone pinned). */
  added: DeviceBundle[];
  /** Already pinned deviceIds whose keys changed; the old pins stay intact until verification. */
  replaced: DeviceBundle[];
  /** True when someone who was already pinned gained a device or changed one: tell the user. */
  changed: boolean;
  /** userIds affected by `changed`. */
  changedUsers: number[];
  /** Bundles ignored because their signature or shape did not verify. */
  invalid: number;
}

const epochKey = (server: string, scope: Scope, channelId: string, epoch: number) =>
  `${server}\0${scope}\0${channelId}\0${String(epoch).padStart(12, '0')}`;

export class E2eeStore {
  private wrapKey?: Promise<CryptoKey>;
  private pinQueue: Promise<unknown> = Promise.resolve();
  private readonly backend: KvBackend;

  constructor(backend?: KvBackend) {
    this.backend = backend ?? indexedDbBackend();
  }

  private key(): Promise<CryptoKey> {
    return (this.wrapKey ??= (async () => {
      const fresh = await globalThis.crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, ['encrypt', 'decrypt']);
      return (await this.backend.putIfAbsent('meta', 'wrap-key', fresh)) as CryptoKey;
    })());
  }

  private async write(store: StoreName, key: string, value: unknown): Promise<void> {
    const iv = randomBytes(12);
    const plain = utf8(JSON.stringify(value));
    let ct: Bytes;
    try {
      ct = await aesEncrypt(await this.key(), iv, plain, utf8(store + '\0' + key));
    } finally {
      plain.fill(0);
    }
    await this.backend.put(store, key, { iv, ct } satisfies SealedValue);
  }

  private async read<T>(store: StoreName, key: string): Promise<T | null> {
    const v = (await this.backend.get(store, key)) as SealedValue | undefined;
    if (!v) return null;
    const plain = await aesDecrypt(await this.key(), v.iv, v.ct, utf8(store + '\0' + key));
    try {
      return JSON.parse(fromUtf8(plain)) as T;
    } finally {
      plain.fill(0);
    }
  }

  async loadDevice(server: string): Promise<Device | null> {
    const d = await this.read<StoredDevice | {bundle: DeviceBundle; credential: string}>('devices', server);
    if (!d) return null;
    if ('credential' in d) {
      if (!nativeKeys || !verifyBundle(d.bundle)) throw new Error('Protected identity unavailable.');
      return d;
    }
    if (nativeKeys) {
      const device = await protectedDevice(d.bundle.userId, d);
      await this.saveDevice(server, device);
      return device;
    }
    return {
      bundle: d.bundle,
      secrets: { x25519: unb64(d.secrets.x25519, 32), mlkem: unb64(d.secrets.mlkem, 2400), ed25519: unb64(d.secrets.ed25519, 32) },
    };
  }

  async saveDevice(server: string, device: Device): Promise<void> {
    if (!device.secrets) return this.write('devices', server, device);
    const { x25519, mlkem, ed25519 } = device.secrets;
    await this.write('devices', server, {
      bundle: device.bundle,
      secrets: { x25519: b64(x25519), mlkem: b64(mlkem), ed25519: b64(ed25519) },
    } satisfies StoredDevice);
  }

  /**
   * This computer's device for an account on a server, created on first use.
   * A device stored by an older version under the server alone moves to the
   * account it belongs to, with its epoch secrets, when that account first
   * connects; one of another account is left where it is for that account.
   */
  async deviceFor(server: string, userId: number): Promise<Device> {
    const account = accountKeyOf(server, userId);
    const existing = await this.loadDevice(account);
    if (existing && existing.bundle.userId === userId) return existing;
    // A damaged record from an older version must not block every connect:
    // without it, this computer starts a new device.
    const legacy = await this.loadDevice(server).catch(() => null);
    if (legacy && legacy.bundle.userId === userId) {
      await this.saveDevice(account, legacy);
      await this.migrateEpochs(server, account);
      await this.backend.delete('devices', server);
      return legacy;
    }
    const device = nativeKeys ? await protectedDevice(userId) : createDevice(userId);
    await this.saveDevice(account, device);
    return device;
  }

  /**
   * After leaving a server (member.leave): deletes this computer's device for
   * the account and every epoch secret it held. Other accounts and servers,
   * pins and verified security codes stay, so a later return is a new device
   * that still recognises the people it knew.
   */
  async forgetAccount(server: string, userId: number): Promise<void> {
    const account = accountKeyOf(server, userId);
    for (const key of await this.backend.keys('epochs', `${account}\0`)) await this.backend.delete('epochs', key);
    await this.backend.delete('devices', account);
    // A record an older version kept under the server alone, for this account,
    // would otherwise be moved back on the next connect.
    const legacy = await this.read<{bundle?: DeviceBundle}>('devices', server).catch(() => null);
    if (legacy?.bundle?.userId === userId) await this.backend.delete('devices', server);
  }

  /**
   * The ID of this computer's device for an account on a server, read without
   * using its keys (so it works while the protected identity can't), or null
   * when there is none or the record can't be read.
   */
  async storedDeviceId(server: string, userId: number): Promise<string | null> {
    for (const key of [accountKeyOf(server, userId), server]) {
      const record = await this.read<{bundle?: DeviceBundle}>('devices', key).catch(() => null);
      if (record?.bundle?.userId === userId && typeof record.bundle.deviceId === 'string') return record.bundle.deviceId;
    }
    return null;
  }

  /** Moves epoch secrets stored under the server alone to an account's key. */
  private async migrateEpochs(server: string, account: string): Promise<void> {
    for (const scope of ['text', 'voice'] satisfies Scope[]) {
      const prefix = `${server}\0${scope}\0`;
      for (const key of await this.backend.keys('epochs', prefix)) {
        const rest = key.slice(server.length + 1);
        const value = await this.read<string>('epochs', key).catch(() => null);
        if (value !== null) await this.write('epochs', `${account}\0${rest}`, value);
        await this.backend.delete('epochs', key);
      }
    }
  }

  /** `account` is accountKeyOf(server, userId). */
  saveEpochSecret(server: string, scope: Scope, channelId: string, epoch: number, secret: Uint8Array): Promise<void> {
    return this.write('epochs', epochKey(server, scope, channelId, epoch), b64(secret));
  }

  async loadEpochSecret(server: string, scope: Scope, channelId: string, epoch: number): Promise<Bytes | null> {
    const s = await this.read<string>('epochs', epochKey(server, scope, channelId, epoch));
    return s === null ? null : unb64(s, 32);
  }

  /** Epoch numbers held for a channel, ascending. */
  async listEpochs(server: string, scope: Scope, channelId: string): Promise<number[]> {
    const prefix = `${server}\0${scope}\0${channelId}\0`;
    const keys = await this.backend.keys('epochs', prefix);
    return keys.map((k) => Number(k.slice(prefix.length))).filter(Number.isSafeInteger).sort((a, b) => a - b);
  }

  async verifications(account: string): Promise<Record<string, string>> {
    return (await this.read<Record<string, string>>('pins', account + '\0verified')) ?? {};
  }

  verifyCode(account: string, user: number, code: string): Promise<void> {
    const run = this.pinQueue.then(async () => {
      const codes = await this.verifications(account);
      await this.write('pins', account + '\0verified', { ...codes, [user]: code });
    });
    this.pinQueue = run.catch(() => undefined);
    return run;
  }

  async pinned(server: string, userId: number): Promise<DeviceBundle[]> {
    return (await this.read<DeviceBundle[]>('pins', `${server}\0${userId}`)) ?? [];
  }

  /**
   * Trust on first use. Bundles may belong to several people. A person seen for the first time is
   * pinned silently; a new or re-keyed device for someone already pinned sets `changed`. Pins are
   * never removed here (a device missing from the list is not a security event).
   */
  pin(server: string, bundles: DeviceBundle[]): Promise<PinResult> {
    // Serialised: pin is read-modify-write per person.
    const run = this.pinQueue.then(() => this.pinNow(server, bundles));
    this.pinQueue = run.catch(() => undefined);
    return run;
  }

  private async pinNow(server: string, bundles: DeviceBundle[]): Promise<PinResult> {
    const result: PinResult = { added: [], replaced: [], changed: false, changedUsers: [], invalid: 0 };
    const byUser = new Map<number, DeviceBundle[]>();
    for (const b of bundles) {
      if (!verifyBundle(b)) {
        result.invalid++;
        continue;
      }
      byUser.set(b.userId, [...(byUser.get(b.userId) ?? []), b]);
    }
    for (const [userId, incoming] of byUser) {
      const pins = await this.pinned(server, userId);
      const firstSight = pins.length === 0;
      let touched = false;
      for (const b of incoming) {
        const i = pins.findIndex((p) => p.deviceId === b.deviceId);
        if (i < 0) {
          pins.push(b);
          result.added.push(b);
          touched = true;
        } else if (!sameDeviceKeys(pins[i], b)) {
          result.replaced.push(b);
        }
      }
      if (!touched && !result.replaced.some(b => b.userId === userId)) continue;
      if (touched) await this.write('pins', `${server}\0${userId}`, pins);
      if (!firstSight) {
        result.changed = true;
        result.changedUsers.push(userId);
      }
    }
    return result;
  }
}
