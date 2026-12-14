import { invoke } from "@tauri-apps/api/core";
import { b64, utf8 } from "../services/voice/e2ee/codec";
import { archiveRecords, MAX_HANDOFF } from "../services/voice/e2ee/handoff";
import { indexedDbBackend } from "../services/voice/e2ee/store";
import { packsForMigration } from "../services/voice/sounds";

/** Only run before restoring the session, when no voice or messaging writer is active. */
export async function stageHandoff(): Promise<void> {
  const preferences: Record<string, string> = {};
  for (let i = 0; i < localStorage.length; i++) {
    const key = localStorage.key(i);
    if (!key?.startsWith("invid.")) continue;
    const value = localStorage.getItem(key);
    if (value === null) throw Error("Storage changed during migration");
    preferences[key] = value;
  }
  const records = await archiveRecords(indexedDbBackend());
  const packs = [];
  let size = 0;
  for (const pack of await packsForMigration()) {
    const files = [];
    for (const [event, blob] of Object.entries(pack.files)) {
      size += blob.size;
      if (size > MAX_HANDOFF) throw Error("Sound packs exceed migration limit");
      files.push({ event, type: blob.type, data: b64(new Uint8Array(await blob.arrayBuffer())) });
    }
    packs.push({ id: pack.id, name: pack.name, files });
  }
  const payload = utf8(JSON.stringify({ schema: 1, source: "1.0.0", preferences, records, packs }));
  try {
    if (payload.length > MAX_HANDOFF) throw Error("Migration limit exceeded");
    await invoke("stage_handoff", payload);
  } finally {
    payload.fill(0);
  }
}
