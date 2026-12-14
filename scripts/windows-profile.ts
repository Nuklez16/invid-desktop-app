// A synthetic account in an empty, disposable WebView2 profile. These store
// methods are identical in the released 0.7.0 and the 1.0.0 bridge.
import { accountKeyOf, E2eeStore } from '../src/services/voice/e2ee/store.ts';
import { signDevice } from '../src/services/voice/e2ee/nativeDevice.ts';
import { deviceSigInput } from '../src/services/voice/e2ee/codec.ts';

export async function check(seed: boolean) {
  if (!('__TAURI_INTERNALS__' in window) || location.hostname !== 'tauri.localhost') throw Error('Expected installed desktop');
  const store = new E2eeStore();
  const server = 'bridge.invalid:9987';
  const account = accountKeyOf(server, 91);
  const prefs = JSON.stringify({ muted: true, flash: false, spellcheck: false });
  const bookmarks = JSON.stringify([{host: 'bridge.invalid', port: 9987, name: 'Fixture', pin: 'ab'.repeat(32), serverId: 'test-server'}]);
  if (seed) {
    if (await store.loadDevice(account)) throw Error('Expected empty fixture');
    const device = await store.deviceFor(server, 91);
    await store.pin(server, [device.bundle]);
    await store.saveEpochSecret(account, 'text', 'history', 1, crypto.getRandomValues(new Uint8Array(32)));
    localStorage.setItem('invid.prefs', prefs);
    localStorage.setItem('invid.voice.servers', bookmarks);
  }
  // Only load on the destination. Creating a fresh identity would invalidate the check.
  const device = await store.loadDevice(account);
  const epoch = await store.loadEpochSecret(account, 'text', 'history', 1);
  const pins = await store.pinned(server, 91);
  if (!device?.credential || device.secrets || !epoch || pins.length !== 1 ||
      pins[0].sig !== device.bundle.sig || localStorage.getItem('invid.prefs') !== prefs ||
      localStorage.getItem('invid.voice.servers') !== bookmarks) throw Error('Fixture missing or changed');
  const sig = await signDevice(device, deviceSigInput(device.bundle));
  if (sig !== device.bundle.sig) throw Error('Unable to sign with original protected device');
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(JSON.stringify([device.bundle, Array.from(epoch), pins])));
  epoch.fill(0);
  return Array.from(new Uint8Array(digest)).join('-');
}
