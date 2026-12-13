// End-to-end encryption keys for one server connection (docs/e2ee.md in the
// voice server): this computer's device, the devices of everyone else (pinned
// on first sight), and the epoch secrets of each channel's text and voice.
// VoiceClient feeds it the server's events and asks it to seal and open text.

import { signDevice } from "./e2ee/nativeDevice.ts";
import {
  utf8, accountKeyOf,
  createCommit,
  createShare,
  deriveAesKey,
  E2eeStore,
  newEpochSecret,
  openCommit,
  openFileMeta,
  openMessage,
  openPoke,
  sealFileMeta,
  sealPoke,
  sealMessage,
  securityCode, sameDeviceKeys,
  serverKeyOf,
  verifyBundle,
  verifyCommit,
  type Bytes,
  type Commit,
  type Device,
  type DeviceBundle,
  type FileRecord,
  type MessageMentions,
  type Purpose,
  type Sealed,
  type SealedAttachment,
  type SealedPoke,
} from "./e2ee/index.ts";
import { DEVICE_KEYS_CODE, DEVICE_KEYS_MESSAGE } from "./deviceReset.ts";
import { VoiceError, type OpenedFile, type OpenedText } from "./types.ts";

/** A text epoch older than this is replaced by the next person to send. */
const ROTATE_MS = 24 * 60 * 60 * 1000;
/** How long a sender waits for someone to share the newest key before starting a new epoch. */
const SHARE_WAIT_MS = 5_000;
/** How often a channel's keys are asked for again while a message waits for one. */
const REFETCH_MS = 10_000;
/**
 * How long a text epoch's key is asked for before a message sealed with it is
 * given up on as never shared with this device (its sender may since have
 * been banned, so nobody can vouch for it). Asked once more on reconnect.
 */
export const UNSHARED_AFTER_MS = 2 * 60 * 1000;

export interface KeyHost {
  nativeText?(): import("./nativeText").NativeText | undefined;
  request<T>(op: string, data: Record<string, unknown>): Promise<T>;
  /** People already pinned whose devices changed. */
  keysChanged(userIds: number[]): void;
  /** Text keys for a channel arrived. */
  textKeys(channelId: string): void;
  /** The server's history device came or went. */
  historyChanged(on: boolean): void;
  /** Devices new to this person's own account appeared on the server (each reported once). */
  ownDevicesAdded(count: number): void;
  /**
   * Whether someone can view a channel (or a thread's channel), so a new text
   * epoch goes only to them: the server refuses a commit wrapped for anyone
   * else. `strict` asks for certainty (people online, whose roles are known);
   * otherwise a best guess. Missing: everyone can.
   */
  mayRead?(channelId: string, userId: number, strict: boolean): boolean;
}

/** One of this person's devices on the server. */
export interface OwnDevice {
  deviceId: string;
  createdAt: number;
  /** The device of this computer. */
  current: boolean;
}

interface Reply {
  created: boolean;
  stored: string[];
}

export class KeyManager {
  private server = "";
  /** The server and account together, which device and epoch records are kept under. */
  private account = "";
  private me = 0;
  private device?: Device;
  /** Verified bundles of every device of everyone not banned, by id, as the server last listed them. */
  private devices = new Map<string, DeviceBundle>();
  private directory = new Map<string, DeviceBundle>();
  private verified = new Set<number>();
  private blocked = new Set<number>();
  /** Every pinned bundle seen, including people since banned, for checking old messages. */
  private readonly known = new Map<string, DeviceBundle>();
  private history: DeviceBundle | null = null;
  /** Text epoch secrets loaded or received, by channel and epoch. */
  private text = new Map<string, Map<number, Bytes>>();
  /** When each text epoch began, as far as the commits seen say. */
  private born = new Map<string, Map<number, number>>();
  /** The newest text epoch each channel has, as far as is known. */
  private latest = new Map<string, number>();
  private synced = new Map<string, Promise<void>>();
  private fetchedAt = new Map<string, number>();
  private aesKeys = new Map<string, Promise<CryptoKey>>();
  private creating = new Map<string, Promise<void>>();
  private waiters = new Set<() => void>();
  /** Bind the authenticated MLS plaintext to this envelope until archive decryption. */
  private live = new WeakMap<Sealed, Uint8Array>();
  /** Which message each uid was first seen in (replay protection). */
  private uids = new Map<string, number>();
  /** When each missing text epoch was first needed, by channel and epoch. */
  private wanted = new Map<string, number>();
  private generation = 0;
  /** Bumped per `devices` list, so a slow older list never replaces a newer one. */
  private devicesSeq = 0;
  private pinning = Promise.resolve();
  private readonly rosterWaiters = new Set<() => void>();

  private readonly host: KeyHost;
  private readonly store: E2eeStore;

  // Fields written out, not as parameter properties, so Node can run this file's unit tests.
  constructor(host: KeyHost, store = new E2eeStore()) {
    this.host = host;
    this.store = store;
  }

  /** Loads (or makes) this computer's device for the server and returns its bundle to register. */
  async start(host: string, port: number, userId: number): Promise<DeviceBundle> {
    const server = serverKeyOf(host.toLowerCase(), port);
    if (server !== this.server || userId !== this.me) {
      this.clearSecrets();
      this.born.clear();
      this.latest.clear();
      this.live = new WeakMap();
      this.uids.clear();
      this.known.clear();
      this.wanted.clear();
    }
    this.directory.clear();
    this.verified.clear();
    this.blocked.clear();
    this.generation += 1;
    this.synced.clear();
    this.fetchedAt.clear();
    this.creating.clear();
    this.server = server;
    this.account = accountKeyOf(server, userId);
    this.me = userId;
    const generation = this.generation;
    // A stored device that can't be loaded (a damaged record, or a protected
    // identity from another Windows profile) is offered a reset by the UI.
    const device = await this.store.deviceFor(server, userId).catch(() => {
      throw new VoiceError(DEVICE_KEYS_CODE, DEVICE_KEYS_MESSAGE);
    });
    if (generation !== this.generation) throw new VoiceError("cancelled", "The connection was cancelled.");
    this.device = device;
    this.devices = new Map([[this.device.bundle.deviceId, this.device.bundle]]);
    this.directory = new Map(this.devices);
    this.known.set(this.device.bundle.deviceId, this.device.bundle);
    return this.device.bundle;
  }

  stop(): void {
    this.generation += 1;
    if (this.device?.secrets) for (const bytes of Object.values(this.device.secrets)) bytes.fill(0);
    this.device = undefined;
    this.clearSecrets();
    this.synced.clear();
    for (const wake of this.waiters) wake();
  }

  private clearSecrets(): void {
    for (const epochs of this.text.values()) for (const secret of epochs.values()) secret.fill(0);
    this.text.clear();
    this.aesKeys.clear();
  }

  /** Leaving the server: deletes this computer's stored device and keys for the current account. */
  async forgetAccount(): Promise<void> {
    const { server, me } = this;
    if (server && me) await this.store.forgetAccount(server, me);
  }

  /** Resetting a server's keys: deletes this computer's device and keys for an account there, connected or not. */
  async forgetDevice(host: string, port: number, userId: number): Promise<void> {
    const server = serverKeyOf(host.toLowerCase(), port);
    if (server === this.server && userId === this.me) this.stop();
    await this.store.forgetAccount(server, userId);
  }

  /** This computer's device ID for an account on a server, read without its keys; null if unreadable. */
  storedDeviceId(host: string, port: number, userId: number): Promise<string | null> {
    return this.store.storedDeviceId(serverKeyOf(host.toLowerCase(), port), userId);
  }

  /**
   * Forgets everything held in memory, zeroing the secrets: for when the
   * person leaves the server or signs out. Stored keys stay on disk.
   */
  wipe(): void {
    this.stop();
    this.directory.clear();
    this.verified.clear();
    this.blocked.clear();
    this.born.clear();
    this.latest.clear();
    this.live = new WeakMap();
    this.uids.clear();
    this.known.clear();
    this.wanted.clear();
    this.devices = new Map();
    this.history = null;
    this.server = "";
    this.account = "";
    this.me = 0;
  }

  // Devices

  /** The server's list of devices: checked, pinned, and any change for someone already pinned reported. */
  setDevices(list: unknown): Promise<void> {
    this.pinning = this.pinDevices(list);
    for (const wake of this.rosterWaiters) wake();
    return this.pinning;
  }

  async deviceProof(challenge: unknown): Promise<string> {
    if (!this.device || typeof challenge !== "string" || !/^[A-Za-z0-9_-]{43}$/.test(challenge)) {
      throw new VoiceError("identity", "The server did not provide a valid device challenge.");
    }
    const data = utf8("invid-device-proof-v2\n" + JSON.stringify([this.device.bundle.deviceId, challenge]));
    // The first use of a protected identity: where DPAPI refuses after a profile change.
    return signDevice(this.device, data).catch(() => {
      throw new VoiceError(DEVICE_KEYS_CODE, DEVICE_KEYS_MESSAGE);
    });
  }

  async approveRoster(roster: unknown): Promise<{ device: string; credential?: string }> {
    // A text roster can overtake the signed device list on the control
    // stream. Only wait for missing pins, never accept a mismatched key.
    const generation = this.generation;
    const until = performance.now() + 5000;
    while (true) {
      const pending = this.pinning;
      await pending;
      if (generation !== this.generation || !Array.isArray(roster) || performance.now() >= until ||
          roster.every((member) => this.directory.has(member?.device))) break;
      if (pending !== this.pinning) continue;
      await new Promise<void>((resolve) => {
        const wake = () => {
          clearTimeout(timer);
          this.rosterWaiters.delete(wake);
          resolve();
        };
        const timer = setTimeout(wake, until - performance.now());
        this.rosterWaiters.add(wake);
      });
    }
    if (generation !== this.generation || !this.device || !this.trustsRoster(roster)) {
      throw new VoiceError("identity", "Check the device security codes before joining this group.");
    }
    return { device: this.device.bundle.deviceId, credential: this.device.credential };
  }

  trustsRoster(roster: unknown): boolean {
    return !!this.device && Array.isArray(roster) && roster.some(member => member?.device === this.device?.bundle.deviceId) &&
      roster.every((member) => {
        const bundle = this.devices.get(member?.device);
        return bundle && bundle.userId === member.user && bundle.ed25519 === member.signingKey;
      });
  }

  private async pinDevices(list: unknown): Promise<void> {
    if (!this.device || !Array.isArray(list)) return;
    const seq = ++this.devicesSeq;
    const generation = this.generation;
    const valid = list.filter((bundle): bundle is DeviceBundle => verifyBundle(bundle) && bundle.userId !== 0);
    const directory = new Map(valid.map(bundle => [bundle.deviceId, bundle]));
    if (directory.size !== valid.length) throw new VoiceError("identity", "Duplicate device identity.");
    directory.set(this.device.bundle.deviceId, this.device.bundle);
    const account = this.account;
    const server = this.server;
    const codes = await this.store.verifications(account);
    const verified = new Set<number>();
    const blocked = new Set<number>();
    for (const [id, code] of Object.entries(codes)) {
      const user = Number(id);
      const bundles = [...directory.values()].filter(bundle => bundle.userId === user);
      if (!bundles.length) continue;
      if (await securityCode(bundles) === code) verified.add(user);
      else blocked.add(user);
    }
    if (seq !== this.devicesSeq || generation !== this.generation) return;
    const result = await this.store.pin(server, valid.filter(bundle => !blocked.has(bundle.userId)));
    for (const bundle of result.replaced) if (!verified.has(bundle.userId)) blocked.add(bundle.userId);
    if (seq !== this.devicesSeq || generation !== this.generation || !this.device) return;
    const others = [...new Set([
      ...result.changedUsers.filter(id => id !== this.me && !verified.has(id)),
      ...[...blocked].filter(id => !this.blocked.has(id)),
    ])];
    this.directory = directory;
    this.verified = verified;
    this.blocked = blocked;
    this.devices = new Map([...directory].filter(([, bundle]) => !blocked.has(bundle.userId)));
    this.devices.set(this.device.bundle.deviceId, this.device.bundle);
    for (const bundle of this.devices.values()) this.known.set(bundle.deviceId, bundle);
    if (others.length) this.host.keysChanged(others);
    // A device new to this person's own account, other than this computer's, once pinned before.
    if (result.changedUsers.includes(this.me)) {
      const current = this.device.bundle.deviceId;
      const fresh = [...result.added, ...result.replaced].filter((bundle) => bundle.userId === this.me && bundle.deviceId !== current);
      if (fresh.length) this.host.ownDevicesAdded(fresh.length);
    }
  }

  /** The server's history device, checked. Returns whether there is one. */
  setHistory(bundle: unknown): boolean {
    const valid = bundle && verifyBundle(bundle) && bundle.userId === 0 ? bundle : null;
    const was = Boolean(this.history);
    this.history = valid;
    if (was !== Boolean(valid)) this.host.historyChanged(Boolean(valid));
    return Boolean(valid);
  }

  /** The bundle a commit or share may be signed by: a listed device, or the history device. */
  private signer(deviceId: string, allowHistory: boolean): DeviceBundle | undefined {
    if (allowHistory && this.history?.deviceId === deviceId) return this.history;
    return this.devices.get(deviceId);
  }

  private matchesSigner(bundle: DeviceBundle): boolean {
    const signer = this.signer(bundle.deviceId, true);
    return !!signer && signer.userId === bundle.userId && sameDeviceKeys(signer, bundle);
  }

  /** The pinned bundle of a device that sealed something, if it is `userId`'s. */
  private async senderBundle(deviceId: string, userId: number): Promise<DeviceBundle | undefined> {
    let found = this.known.get(deviceId);
    if (!found) {
      const generation = this.generation;
      const pins = await this.store.pinned(this.server, userId);
      if (generation !== this.generation) return undefined;
      for (const bundle of pins) if (!this.known.has(bundle.deviceId)) this.known.set(bundle.deviceId, bundle);
      found = this.known.get(deviceId);
    }
    return found && found.userId === userId ? found : undefined;
  }

  /** This person's devices as the server lists them, oldest first, marking the one on this computer. */
  ownDevices(): OwnDevice[] {
    const mine = this.device?.bundle.deviceId;
    return [...this.directory.values()]
      .filter((bundle) => bundle.userId === this.me)
      .sort((left, right) => left.createdAt - right.createdAt)
      .map((bundle) => ({ deviceId: bundle.deviceId, createdAt: bundle.createdAt, current: bundle.deviceId === mine }));
  }

  async securityCode(userId: number): Promise<string | null> {
    if (!this.device) return null;
    const bundles = [...this.directory.values()].filter(bundle => bundle.userId === userId);
    return bundles.length ? securityCode(bundles) : null;
  }

  trust(userId: number): "verified" | "changed" | "unverified" {
    return this.blocked.has(userId) ? "changed" : this.verified.has(userId) ? "verified" : "unverified";
  }

  async confirmCode(userId: number, code: string): Promise<void> {
    const generation = this.generation;
    const revision = this.devicesSeq;
    const changed = () => generation !== this.generation || revision !== this.devicesSeq || !this.device;
    const stale = new VoiceError("identity", "The device list changed. Compare the new security code.");
    await this.pinning;
    if (await this.securityCode(userId) !== code || changed()) throw stale;
    await this.store.verifyCode(this.account, userId, code);
    if (changed()) throw stale;
    await this.setDevices([...this.directory.values()]);
    if (generation !== this.generation || !this.verified.has(userId)) throw stale;
  }

  // Text epochs

  private textMap(channelId: string): Map<number, Bytes> {
    let map = this.text.get(channelId);
    if (!map) this.text.set(channelId, (map = new Map()));
    return map;
  }

  private noteEpoch(channelId: string, epoch: number, createdAt?: number): void {
    if (epoch > (this.latest.get(channelId) ?? 0)) this.latest.set(channelId, epoch);
    if (createdAt === undefined) return;
    let map = this.born.get(channelId);
    if (!map) this.born.set(channelId, (map = new Map()));
    // A share is made after its epoch began, so the earliest commit seen counts.
    map.set(epoch, Math.min(map.get(epoch) ?? Infinity, createdAt));
  }

  private async secret(channelId: string, epoch: number): Promise<Bytes | null> {
    const held = this.text.get(channelId)?.get(epoch);
    if (held) return held;
    if (!this.server || !this.device) return null;
    const generation = this.generation;
    const stored = await this.store.loadEpochSecret(this.account, "text", channelId, epoch).catch(() => null);
    if (generation !== this.generation) {
      stored?.fill(0);
      return null;
    }
    if (stored) this.textMap(channelId).set(epoch, stored);
    return stored;
  }

  private async hold(channelId: string, epoch: number, secret: Bytes, createdAt?: number): Promise<void> {
    this.textMap(channelId).set(epoch, secret);
    this.noteEpoch(channelId, epoch, createdAt);
    this.wanted.delete(`${channelId}\0${epoch}`);
    await this.store.saveEpochSecret(this.account, "text", channelId, epoch, secret).catch(() => undefined);
    for (const wake of this.waiters) wake();
    this.host.textKeys(channelId);
  }

  private key(channelId: string, epoch: number, purpose: Purpose): Promise<CryptoKey | null> {
    const id = `${channelId}\0${epoch}\0${purpose}`;
    const cached = this.aesKeys.get(id);
    if (cached) return cached;
    const generation = this.generation;
    return this.secret(channelId, epoch).then((secret) => {
      if (!secret || generation !== this.generation) return null;
      const made = deriveAesKey(secret, purpose, channelId, epoch);
      this.aesKeys.set(id, made);
      return made;
    });
  }

  /** Asks the server for the channel's text epochs this device holds, once per connection unless forced. */
  sync(channelId: string, force = false): Promise<void> {
    const known = this.synced.get(channelId);
    if (known && !force) return known;
    const generation = this.generation;
    const run = (async () => {
      this.fetchedAt.set(channelId, Date.now());
      const reply = await this.host.request<{ latest: number; epochs: Commit[] }>("e2ee.keys", { channelId });
      if (generation !== this.generation) return;
      this.noteEpoch(channelId, Number(reply.latest) || 0);
      for (const commit of reply.epochs ?? []) await this.acceptText(commit);
    })();
    this.synced.set(channelId, run);
    run.catch(() => {
      if (this.synced.get(channelId) === run) this.synced.delete(channelId);
    });
    return run;
  }

  /**
   * Notes that an epoch's key is needed and not held. Returns true once it
   * has been asked for long enough to give up on: it was never shared here.
   */
  private givenUp(channelId: string, epoch: number): boolean {
    const id = `${channelId}\0${epoch}`;
    const since = this.wanted.get(id);
    if (since === undefined) {
      this.wanted.set(id, Date.now());
      return false;
    }
    return Date.now() - since >= UNSHARED_AFTER_MS;
  }

  /** Asks again for a channel's keys while something waits for one, at most every few seconds. */
  private refetch(channelId: string): void {
    if (Date.now() - (this.fetchedAt.get(channelId) ?? 0) < REFETCH_MS) return;
    this.sync(channelId, true).catch(() => undefined);
  }

  /** A text commit (new epoch or share) delivered to this device: checked, opened and kept. */
  private async acceptText(commit: Commit): Promise<boolean> {
    if (!this.device || commit?.scope !== "text" || typeof commit.channelId !== "string") return false;
    const device = this.device;
    const sender = this.signer(commit.sender, true);
    if (!sender || !(await verifyCommit(commit, sender))) return false;
    this.noteEpoch(commit.channelId, commit.epoch, commit.createdAt);
    if (await this.secret(commit.channelId, commit.epoch)) return true;
    let secret: Bytes;
    try {
      secret = await openCommit(commit, device);
      if (device !== this.device || sender !== this.signer(commit.sender, true)) {
        secret.fill(0);
        return false;
      }
    } catch {
      return false;
    }
    await this.hold(commit.channelId, commit.epoch, secret, commit.createdAt);
    return true;
  }

  private waitFor(ready: () => Promise<boolean>, ms: number): Promise<boolean> {
    return new Promise((resolve) => {
      let done = false;
      const finish = (value: boolean) => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        this.waiters.delete(check);
        resolve(value);
      };
      const check = () => void ready().then((ok) => { if (ok) finish(true); });
      const timer = setTimeout(() => void ready().then(finish), ms);
      this.waiters.add(check);
      check();
    });
  }

  /**
   * Every device a new text epoch is for: everyone's who is not banned and
   * can view the channel, and the history device. Anyone left out by mistake
   * gets the key shared later, as a newcomer does.
   */
  private textRecipients(channelId: string, strict = false): DeviceBundle[] {
    const own = this.device?.bundle.userId;
    const viewers = [...this.devices.values()].filter((bundle) => bundle.userId === own || (this.host.mayRead?.(channelId, bundle.userId, strict) ?? true));
    return [...viewers, ...(this.history ? [this.history] : [])];
  }

  /**
   * Starts text epoch `epoch` for `recipients`. If another device made that
   * epoch first, its secret is dropped and the other one is waited for.
   */
  private newTextEpoch(channelId: string, epoch: number, recipients: DeviceBundle[], fallback?: () => DeviceBundle[]): Promise<void> {
    const running = this.creating.get(channelId);
    if (running) return running;
    const run = (async () => {
      const device = this.device;
      if (!device) throw new VoiceError("disconnected", "You are not connected to the server.");
      const secret = newEpochSecret();
      const publish = async (targets: DeviceBundle[]) => {
        const commit = await createCommit({ scope: "text", channelId, epoch, secret, sender: device, recipients: targets });
        if (this.device !== device || targets.some(bundle => !this.matchesSigner(bundle))) {
          throw new VoiceError("identity", "The list of trusted devices changed. Retry sending.");
        }
        const reply = await this.host.request<Reply & Record<string, unknown>>("e2ee.commit", { commit });
        return { reply, createdAt: commit.createdAt };
      };
      try {
        const { reply, createdAt } = await publish(recipients).catch(failure => {
          if (failure instanceof VoiceError && failure.code === "invalid" && fallback) return publish(fallback());
          throw failure;
        });
        if (this.device !== device) return;
        if (reply.created) {
          await this.hold(channelId, epoch, secret.slice(), createdAt);
        } else {
          this.noteEpoch(channelId, epoch);
          if (!(await this.waitFor(async () => Boolean(await this.secret(channelId, epoch)), 3_000))) await this.sync(channelId, true);
        }
      } catch (failure) {
        if (this.device !== device) return;
        if (!(failure instanceof VoiceError && failure.code === "stale")) throw failure;
        await this.sync(channelId, true);
      } finally {
        secret.fill(0);
      }
    })();
    this.creating.set(channelId, run);
    void run.finally(() => {
      if (this.creating.get(channelId) === run) this.creating.delete(channelId);
    }).catch(() => undefined);
    return run;
  }

  /** The text epoch to seal with now, making the channel's first or a newer one when needed. */
  async sendingEpoch(channelId: string): Promise<number> {
    await this.sync(channelId);
    for (let attempt = 0; attempt < 3; attempt++) {
      const latest = this.latest.get(channelId) ?? 0;
      if (latest === 0) {
        await this.newTextEpoch(channelId, 1, this.textRecipients(channelId), () => this.textRecipients(channelId, true));
        continue;
      }
      if (await this.secret(channelId, latest)) {
        const born = this.born.get(channelId)?.get(latest);
        if (born !== undefined && Date.now() - born > ROTATE_MS && attempt === 0) {
          // Rotation: a sender whose epoch is a day old starts the next one.
          await this.newTextEpoch(channelId, latest + 1, this.textRecipients(channelId), () => this.textRecipients(channelId, true)).catch(() => undefined);
          if (await this.secret(channelId, latest + 1)) return latest + 1;
        }
        return latest;
      }
      // Someone online may share the newest key; if nobody does, start a new epoch.
      this.refetch(channelId);
      if (await this.waitFor(async () => Boolean(await this.secret(channelId, latest)), SHARE_WAIT_MS)) return latest;
      await this.newTextEpoch(channelId, latest + 1, this.textRecipients(channelId), () => this.textRecipients(channelId, true));
    }
    throw new VoiceError("no_key", "This channel's keys haven't reached you yet. Try again in a moment.");
  }

  /** e2ee.need: shares the epochs this device holds with a device that lacks them. */
  async need(channelId: string, deviceId: string, epochs: number[]): Promise<void> {
    const device = this.device;
    const recipient = this.signer(deviceId, true);
    if (!device || !recipient || !Array.isArray(epochs)) return;
    for (const epoch of epochs) {
      const secret = Number.isSafeInteger(epoch) ? await this.secret(channelId, epoch) : null;
      if (!secret) continue;
      const commit = await createShare({ scope: "text", channelId, epoch, secret, sender: device, recipient });
      if (device !== this.device || !this.matchesSigner(recipient)) return;
      await this.host.request("e2ee.commit", { commit: { ...commit, share: true } }).catch(() => undefined);
    }
  }

  /** e2ee.rekey: the server asks this device to start an epoch for `devices`. */
  async rekey(scope: string, channelId: string, epoch: number, deviceIds: string[]): Promise<void> {
    if (!this.device || !Array.isArray(deviceIds) || !Number.isSafeInteger(epoch)) return;
    if (scope === "text") {
      const recipients = deviceIds.map((id) => this.signer(id, true)).filter((bundle): bundle is DeviceBundle => Boolean(bundle));
      if (recipients.length) await this.newTextEpoch(channelId, epoch, recipients);
    }
  }

  /** A signed archive epoch or history share for this device. */
  async commit(commit: Commit): Promise<void> {
    if (commit?.scope === "text") await this.acceptText(commit);
  }

  // Messages and files

  /**
   * Seals text (and its attachments' keys) for a channel or thread (a thread's
   * epochs are its own, keyed by its id). Pass `uid` to seal an edit, and
   * `mentions` for a message that mentions anyone: it is then plaintext v2,
   * its mentions under the signature (send the same object as metadata).
   */
  async seal(channelId: string, body: string, attachments: SealedAttachment[], uid?: string, mentions?: MessageMentions): Promise<Sealed> {
    const device = this.device;
    if (!device) throw new VoiceError("disconnected", "You are not connected to the server.");
    const epoch = await this.sendingEpoch(channelId);
    const textKey = await this.key(channelId, epoch, "text");
    if (!textKey) throw new VoiceError("no_key", "This channel's keys haven't reached you yet. Try again in a moment.");
    const native = this.host.nativeText?.();
    if (this.host.nativeText && !native) throw new VoiceError("disconnected", "Live encryption is unavailable.");
    const live = native ? (payload: string) => native.seal(channelId, epoch, payload) : undefined;
    const { sealed } = await sealMessage({ channelId, epoch, live, authorUserId: this.me, device, textKey, body, attachments, uid, ...(mentions ? { mentions } : {}) });
    return sealed;
  }

  /** Seals a poke's note for `userId`'s devices, as the server lists them. */
  async sealPoke(userId: number, text: string): Promise<SealedPoke> {
    const device = this.device;
    if (!device) throw new VoiceError("disconnected", "You are not connected to the server.");
    const recipients = [...this.devices.values()].filter((bundle) => bundle.userId === userId);
    if (!recipients.length) throw new VoiceError("no_key", "They have no device that can read a note yet. Poke them without one.");
    return sealPoke({ text, device, to: userId, recipients });
  }

  /** A poke's note, or null when it isn't for this device or isn't signed by a pinned device of `from`'s. */
  async openPoke(from: number, sealed: unknown): Promise<string | null> {
    const device = this.device;
    const poke = sealed as SealedPoke;
    if (!device || !poke || typeof poke !== "object" || poke.from !== from || typeof poke.device !== "string") return null;
    try {
      return (await openPoke(poke, { me: device, senderBundle: await this.senderBundle(poke.device, from) })).text;
    } catch {
      return null;
    }
  }

  liveMessage(sealed: Sealed, digest: Uint8Array): void {
    this.live.set(sealed, digest);
  }

  /** Always authenticate the exact envelope, including on edits and history refresh. */
  async open(channelId: string, messageId: number, authorId: number, sealed: Sealed | null): Promise<OpenedText> {
    if (!sealed) return { status: "plain" };
    const generation = this.generation;
    const live = this.live.get(sealed);
    if (!Number.isSafeInteger(sealed.epoch) || sealed.epoch < 1) return { status: "failed" };
    const textKey = await this.key(channelId, sealed.epoch, "text");
    if (!textKey) {
      // Not cached, so a key that does arrive later (or on reconnect) still opens it.
      if (this.givenUp(channelId, sealed.epoch)) return { status: "failed", reason: "unshared" };
      this.refetch(channelId);
      return { status: "waiting" };
    }
    let result: OpenedText;
    try {
      const senderBundle = live === undefined ? await this.senderBundle(sealed.device, authorId) : this.devices.get(sealed.device);
      const message = await openMessage(sealed, { channelId, liveDigest: live, authorUserId: authorId, textKey, senderBundle });
      // A missing historical key is distinct from a known key with an invalid signature.
      if (generation !== this.generation || (live !== undefined && (!senderBundle || !this.matchesSigner(senderBundle))) ||
          (!message.signatureValid && (live !== undefined || senderBundle || this.known.has(sealed.device)))) {
        return { status: "failed" };
      }
      const first = this.uids.get(message.uid);
      if (first !== undefined && first !== messageId) {
        // The same text shown again under another message: a replay.
        result = { status: "failed" };
      } else {
        this.uids.set(message.uid, messageId);
        result = {
          status: "ok", body: message.body, uid: message.uid, attachments: message.attachments, verified: message.signatureValid,
          ...(message.signatureValid && message.mentions ? { mentions: message.mentions } : {}),
        };
      }
    } catch {
      result = { status: "failed" };
    }
    return result;
  }

  /** Seals a channel file's record under the channel's newest files key. */
  async sealFile(channelId: string, record: FileRecord): Promise<Sealed> {
    const device = this.device;
    if (!device) throw new VoiceError("disconnected", "You are not connected to the server.");
    const epoch = await this.sendingEpoch(channelId);
    const filesKey = await this.key(channelId, epoch, "files");
    if (!filesKey) throw new VoiceError("no_key", "This channel's keys haven't reached you yet. Try again in a moment.");
    return sealFileMeta({ channelId, epoch, device, filesKey, record });
  }

  async openFile(channelId: string, uploaderId: number, meta: Sealed | null): Promise<OpenedFile> {
    if (!meta) return { status: "plain" };
    if (!Number.isSafeInteger(meta.epoch) || meta.epoch < 1) return { status: "failed" };
    await this.sync(channelId).catch(() => undefined);
    const filesKey = await this.key(channelId, meta.epoch, "files");
    if (!filesKey) {
      if (this.givenUp(channelId, meta.epoch)) return { status: "failed", reason: "unshared" };
      this.refetch(channelId);
      return { status: "waiting" };
    }
    try {
      const record = await openFileMeta(meta, { channelId, filesKey, senderBundle: await this.senderBundle(meta.device, uploaderId) });
      return { status: "ok", name: record.name, type: record.type, key: record.key, iv: record.iv, verified: record.signatureValid };
    } catch {
      return { status: "failed" };
    }
  }
}
