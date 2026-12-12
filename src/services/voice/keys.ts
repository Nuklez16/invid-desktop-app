// End-to-end encryption keys for one server connection (docs/e2ee.md in the
// voice server): this computer's device, the devices of everyone else (pinned
// on first sight), and the epoch secrets of each channel's text and voice.
// VoiceClient feeds it the server's events and asks it to seal and open text.

import {
  accountKeyOf,
  createCommit,
  createShare,
  deriveAesKey,
  deriveKey,
  E2eeStore,
  newEpochSecret,
  openCommit,
  openFileMeta,
  openMessage,
  openPoke,
  sealFileMeta,
  sealPoke,
  sealMessage,
  securityCode,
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
import { VoiceError, type OpenedFile, type OpenedText } from "./types.ts";

/** A text epoch older than this is replaced by the next person to send. */
const ROTATE_MS = 24 * 60 * 60 * 1000;
/** How long a sender waits for someone to share the newest key before starting a new epoch. */
const SHARE_WAIT_MS = 5_000;
/** How often a channel's keys are asked for again while a message waits for one. */
const REFETCH_MS = 10_000;
const OPENED_MAX = 4_000;
/**
 * How long a text epoch's key is asked for before a message sealed with it is
 * given up on as never shared with this device (its sender may since have
 * been banned, so nobody can vouch for it). Asked once more on reconnect.
 */
export const UNSHARED_AFTER_MS = 2 * 60 * 1000;

export interface KeyHost {
  request<T>(op: string, data: Record<string, unknown>): Promise<T>;
  /** People already pinned whose devices changed. */
  keysChanged(userIds: number[]): void;
  /** Text keys for a channel arrived. */
  textKeys(channelId: string): void;
  /** The server's history device came or went. */
  historyChanged(on: boolean): void;
  /** The voice channel this person is in, if any. */
  voiceChannel(): string | null;
  /** A voice key to use in the channel this person is in. */
  voiceKey(channelId: string, epoch: number, key: Bytes): void;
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
  /** Voice epoch secrets, in memory only, for the channel this person is in. */
  private voice: { channelId: string; epochs: Map<number, Bytes> } | null = null;
  /** What each sealed text opened to, by message id and IV. */
  private opened = new Map<string, OpenedText>();
  /** Which message each uid was first seen in (replay protection). */
  private uids = new Map<string, number>();
  /** When each missing text epoch was first needed, by channel and epoch. */
  private wanted = new Map<string, number>();
  private generation = 0;
  /** Bumped per `devices` list, so a slow older list never replaces a newer one. */
  private devicesSeq = 0;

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
      this.text.clear();
      this.born.clear();
      this.latest.clear();
      this.aesKeys.clear();
      this.opened.clear();
      this.uids.clear();
      this.known.clear();
      this.wanted.clear();
    }
    this.generation += 1;
    this.synced.clear();
    this.fetchedAt.clear();
    this.creating.clear();
    this.voice = null;
    this.server = server;
    this.account = accountKeyOf(server, userId);
    this.me = userId;
    const generation = this.generation;
    const device = await this.store.deviceFor(server, userId);
    if (generation !== this.generation) throw new VoiceError("cancelled", "The connection was cancelled.");
    this.device = device;
    this.devices = new Map([[this.device.bundle.deviceId, this.device.bundle]]);
    this.known.set(this.device.bundle.deviceId, this.device.bundle);
    return this.device.bundle;
  }

  stop(): void {
    this.generation += 1;
    this.device = undefined;
    this.voice = null;
    this.synced.clear();
    for (const wake of this.waiters) wake();
  }

  /**
   * Forgets everything held in memory, zeroing the secrets: for when the
   * person leaves the server or signs out. Stored keys stay on disk.
   */
  wipe(): void {
    this.stop();
    this.forgetVoice();
    for (const epochs of this.text.values()) for (const secret of epochs.values()) secret.fill(0);
    this.text.clear();
    this.born.clear();
    this.latest.clear();
    this.aesKeys.clear();
    this.opened.clear();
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
  async setDevices(list: unknown): Promise<void> {
    if (!this.device || !Array.isArray(list)) return;
    const seq = ++this.devicesSeq;
    const generation = this.generation;
    const valid = list.filter((bundle): bundle is DeviceBundle => verifyBundle(bundle) && bundle.userId !== 0);
    const result = await this.store.pin(this.server, valid);
    // Pins are kept whatever happens; who is reported and listed follows the newest list only.
    if (seq !== this.devicesSeq || generation !== this.generation || !this.device) return;
    const devices = new Map(valid.map((bundle) => [bundle.deviceId, bundle]));
    devices.set(this.device.bundle.deviceId, this.device.bundle);
    this.devices = devices;
    for (const bundle of valid) this.known.set(bundle.deviceId, bundle);
    const others = result.changedUsers.filter((id) => id !== this.me);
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

  /** The pinned bundle of a device that sealed something, if it is `userId`'s. */
  private async senderBundle(deviceId: string, userId: number): Promise<DeviceBundle | undefined> {
    let found = this.known.get(deviceId);
    if (!found) {
      for (const bundle of await this.store.pinned(this.server, userId)) this.known.set(bundle.deviceId, bundle);
      found = this.known.get(deviceId);
    }
    return found && found.userId === userId ? found : undefined;
  }

  /** This person's devices as the server lists them, oldest first, marking the one on this computer. */
  ownDevices(): OwnDevice[] {
    const mine = this.device?.bundle.deviceId;
    return [...this.devices.values()]
      .filter((bundle) => bundle.userId === this.me)
      .sort((left, right) => left.createdAt - right.createdAt)
      .map((bundle) => ({ deviceId: bundle.deviceId, createdAt: bundle.createdAt, current: bundle.deviceId === mine }));
  }

  /** The security code of a person's devices: their pinned devices, or this person's own as the server lists them. */
  async securityCode(userId: number): Promise<string | null> {
    if (!this.device) return null;
    const bundles = userId === this.me
      ? [...this.devices.values()].filter((bundle) => bundle.userId === this.me)
      : await this.store.pinned(this.server, userId);
    return bundles.length ? securityCode(bundles) : null;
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
    if (!this.server) return null;
    const stored = await this.store.loadEpochSecret(this.account, "text", channelId, epoch).catch(() => null);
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
    return this.secret(channelId, epoch).then((secret) => {
      if (!secret) return null;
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
    const sender = this.signer(commit.sender, true);
    if (!sender || !(await verifyCommit(commit, sender))) return false;
    this.noteEpoch(commit.channelId, commit.epoch, commit.createdAt);
    if (await this.secret(commit.channelId, commit.epoch)) return true;
    let secret: Bytes;
    try {
      secret = await openCommit(commit, this.device);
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
      let commit = await createCommit({ scope: "text", channelId, epoch, secret, sender: device, recipients });
      let reply: Reply;
      try {
        try {
          reply = await this.host.request<Reply & Record<string, unknown>>("e2ee.commit", { commit });
        } catch (failure) {
          // Wrapped for someone who can't view the channel (the guess about
          // people offline was wrong): again, for those known to view it.
          if (!(failure instanceof VoiceError && failure.code === "invalid" && fallback)) throw failure;
          commit = await createCommit({ scope: "text", channelId, epoch, secret, sender: device, recipients: fallback() });
          reply = await this.host.request<Reply & Record<string, unknown>>("e2ee.commit", { commit });
        }
      } catch (failure) {
        if (failure instanceof VoiceError && failure.code === "stale") {
          await this.sync(channelId, true);
          return;
        }
        throw failure;
      }
      if (reply.created) {
        await this.hold(channelId, epoch, secret, commit.createdAt);
      } else {
        secret.fill(0);
        this.noteEpoch(channelId, epoch);
        // The winner's commit comes as an event; ask for it if it doesn't.
        if (!(await this.waitFor(async () => Boolean(await this.secret(channelId, epoch)), 3_000))) await this.sync(channelId, true);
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
      await this.host.request("e2ee.commit", { commit: { ...commit, share: true } }).catch(() => undefined);
    }
  }

  /** e2ee.rekey: the server asks this device to start an epoch for `devices`. */
  async rekey(scope: string, channelId: string, epoch: number, deviceIds: string[]): Promise<void> {
    if (!this.device || !Array.isArray(deviceIds) || !Number.isSafeInteger(epoch)) return;
    if (scope === "text") {
      const recipients = deviceIds.map((id) => this.signer(id, true)).filter((bundle): bundle is DeviceBundle => Boolean(bundle));
      if (recipients.length) await this.newTextEpoch(channelId, epoch, recipients);
    } else if (scope === "voice") {
      if (this.host.voiceChannel() !== channelId) return;
      const recipients = deviceIds.map((id) => this.devices.get(id)).filter((bundle): bundle is DeviceBundle => Boolean(bundle));
      if (!recipients.some((bundle) => bundle.deviceId === this.device!.bundle.deviceId)) recipients.push(this.device.bundle);
      const secret = newEpochSecret();
      const commit = await createCommit({ scope: "voice", channelId, epoch, secret, sender: this.device, recipients });
      const reply = await this.host.request<Reply & Record<string, unknown>>("e2ee.commit", { commit }).catch(() => null);
      if (reply?.created) await this.holdVoice(channelId, epoch, secret);
    }
  }

  /** An e2ee.commit event: a text or voice key for this device. */
  async commit(commit: Commit): Promise<void> {
    if (commit?.scope === "text") {
      await this.acceptText(commit);
    } else if (commit?.scope === "voice" && this.device && this.host.voiceChannel() === commit.channelId) {
      const sender = this.signer(commit.sender, false);
      if (!sender || !(await verifyCommit(commit, sender))) return;
      try {
        await this.holdVoice(commit.channelId, commit.epoch, await openCommit(commit, this.device));
      } catch {
        // Not for this device, or altered: ignored.
      }
    }
  }

  // Voice

  private async holdVoice(channelId: string, epoch: number, secret: Bytes): Promise<void> {
    if (this.voice?.channelId !== channelId) this.voice = { channelId, epochs: new Map() };
    this.voice.epochs.set(epoch, secret);
    // Only the last few are kept: LiveKit holds 16 keys by index.
    for (const old of this.voice.epochs.keys()) if (old <= epoch - 4) this.voice.epochs.delete(old);
    const key = await deriveKey(secret, "voice", channelId, epoch);
    if (this.host.voiceChannel() === channelId) this.host.voiceKey(channelId, epoch, key);
  }

  /**
   * Hands the voice keys held for a channel to media again, oldest first so
   * the newest is the one sent with: for rejoining the same channel (after
   * voice dropped, or being moved into it), where the server does not rekey
   * because the people in it did not change.
   */
  async replayVoice(channelId: string): Promise<boolean> {
    const voice = this.voice;
    if (voice?.channelId !== channelId || voice.epochs.size === 0) return false;
    for (const epoch of [...voice.epochs.keys()].sort((a, b) => a - b)) {
      const secret = voice.epochs.get(epoch);
      if (!secret) continue;
      const key = await deriveKey(secret, "voice", channelId, epoch);
      if (this.voice !== voice || this.host.voiceChannel() !== channelId) return false;
      this.host.voiceKey(channelId, epoch, key);
    }
    return true;
  }

  /** Forgets voice keys: they live only while this person is in the channel. */
  forgetVoice(): void {
    if (!this.voice) return;
    for (const secret of this.voice.epochs.values()) secret.fill(0);
    this.voice = null;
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
    const { sealed } = await sealMessage({ channelId, epoch, authorUserId: this.me, device, textKey, body, attachments, uid, ...(mentions ? { mentions } : {}) });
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

  /** Opens a message's sealed text. Cached by message and IV, so an edit opens afresh. */
  async open(channelId: string, messageId: number, authorId: number, sealed: Sealed | null): Promise<OpenedText> {
    if (!sealed) return { status: "plain" };
    const id = `${messageId}\0${sealed.iv}`;
    const cached = this.opened.get(id);
    if (cached) return cached;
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
      const message = await openMessage(sealed, { channelId, authorUserId: authorId, textKey, senderBundle: await this.senderBundle(sealed.device, authorId) });
      const first = this.uids.get(message.uid);
      if (first !== undefined && first !== messageId) {
        // The same text shown again under another message: a replay.
        result = { status: "failed" };
      } else {
        this.uids.set(message.uid, messageId);
        result = {
          status: "ok", body: message.body, uid: message.uid, attachments: message.attachments, verified: message.signatureValid,
          ...(message.mentions ? { mentions: message.mentions } : {}),
        };
      }
    } catch {
      result = { status: "failed" };
    }
    if (this.opened.size > OPENED_MAX) this.opened.clear();
    this.opened.set(id, result);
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
