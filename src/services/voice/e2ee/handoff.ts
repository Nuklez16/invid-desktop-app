// Read inside the original WebView origin. Never generate a key on this path.
import { aesDecrypt } from './primitives.ts';
import { b64, deviceSigInput, fromUtf8, unb64, utf8 } from './codec.ts';
import { verifyBundle } from './device.ts';
import { protectedDevice, signDevice } from './nativeDevice.ts';
import type { KvBackend } from './store.ts';

export const MAX_HANDOFF = 64 * 1024 * 1024;

export async function archiveRecords(backend: KvBackend) {
  const key = await backend.get('meta', 'wrap-key') as CryptoKey | undefined;
  const records: { store: string; slot: string; data: string }[] = [];
  let used = 0;
  for (const store of ['devices', 'epochs', 'pins'] as const) {
    for (const slot of await backend.keys(store, '')) {
      if (!key || key.extractable || key.algorithm.name !== 'AES-GCM') throw Error('Protected archive key unavailable');
      const { iv, ct } = await backend.get(store, slot) as { iv: Uint8Array; ct: Uint8Array };
      const plain = await aesDecrypt(key, iv, ct, utf8(store + '\0' + slot));
      try {
        used += plain.length + slot.length;
        if (used > MAX_HANDOFF) throw Error('Archive exceeds migration limit');
        const record = JSON.parse(fromUtf8(plain));
        let data: string;
        if (store === 'devices') {
          if (!verifyBundle(record?.bundle)) throw Error('Invalid device identity');
          const device = record.secrets
            ? await protectedDevice(record.bundle.userId, record)
            : record;
          if (!device.credential || await signDevice(device, deviceSigInput(device.bundle)) !== device.bundle.sig)
            throw Error('Cannot reopen this device credential');
          // The legacy private keys are never copied into the handoff in raw form.
          const migrated = utf8(JSON.stringify({ bundle: device.bundle, credential: device.credential }));
          try { data = b64(migrated); } finally { migrated.fill(0); }
        } else {
          if (store === 'epochs') unb64(record, 32).fill(0);
          data = b64(plain);
        }
        records.push({ store, slot, data });
      } finally {
        plain.fill(0);
      }
    }
  }
  return records;
}
