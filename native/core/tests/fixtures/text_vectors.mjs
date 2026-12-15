// Regenerates text_vectors.json from the 1.0.0 TypeScript client, the byte
// format reference for native text: node native/core/tests/fixtures/text_vectors.mjs
// The keys are throwaway test keys, generated afresh on each run.
// `node text_vectors.mjs check out.json` instead opens what the native code
// made from these keys (e2ee.rs, native_output_for_the_typescript_client).
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { createDevice } from "../../../../src/services/voice/e2ee/device.ts";
import { createCommit, openCommit, verifyCommit } from "../../../../src/services/voice/e2ee/commit.ts";
import { deriveKey } from "../../../../src/services/voice/e2ee/keys.ts";
import { openMessage, sealMessage } from "../../../../src/services/voice/e2ee/message.ts";
import { b64, unb64 } from "../../../../src/services/voice/e2ee/codec.ts";

if (process.argv[2] === "check") {
  const v = JSON.parse(readFileSync(new URL("./text_vectors.json", import.meta.url), "utf8"));
  const out = JSON.parse(readFileSync(process.argv[3], "utf8"));
  const device = (d) => ({ bundle: d.bundle, secrets: { x25519: unb64(d.secrets.x25519), mlkem: unb64(d.secrets.mlkem), ed25519: unb64(d.secrets.ed25519) } });
  assert.equal(await verifyCommit(out.commit, v.sender.bundle), true);
  assert.equal(await verifyCommit(out.commit, v.recipient.bundle), false);
  assert.equal(b64(await openCommit(out.commit, device(v.recipient))), out.secret);
  const textKey = await deriveKey(unb64(out.secret), "text", "ch_native", 5);
  for (const sealed of [out.sealed, out.legacy]) {
    const opened = await openMessage(sealed, { channelId: "ch_native", authorUserId: 7, textKey, senderBundle: v.sender.bundle });
    assert.equal(opened.body, 'from rust ✓ "quoted"');
    assert.equal(opened.signatureValid, true);
  }
  console.log("The 1.0.0 client verified and opened the native commit, wrap and messages");
  process.exit(0);
}
import { randomBytes } from "../../../../src/services/voice/e2ee/primitives.ts";

const secrets = (d) => ({ x25519: b64(d.secrets.x25519), mlkem: b64(d.secrets.mlkem), ed25519: b64(d.secrets.ed25519) });
const sender = createDevice(7, 1765500000000);
const recipient = createDevice(9, 1765500000001);
const other = createDevice(9, 1765500000002);
const channelId = "ch_vectors";
const epoch = 3;
const secret = randomBytes(32);
const commit = await createCommit({ scope: "text", channelId, epoch, secret, sender, recipients: [recipient.bundle, other.bundle], createdAt: 1765500000123 });
const textKey = await deriveKey(secret, "text", channelId, epoch);
const filesKey = await deriveKey(secret, "files", channelId, epoch);
const common = { channelId, epoch, authorUserId: 7, device: sender, textKey, sentAt: 1765500000456 };
const legacy = await sealMessage({ ...common, body: "legacy archive" });
const live = await sealMessage({ ...common, body: "héllo \"live\" ✓", live: async () => ({ generation: "Z2VuZXJhdGlvbg", mls: "bWxzLXJlY29yZA" }) });
const mentions = await sealMessage({ ...common, body: "hi @sam", mentions: { users: [9], roles: [], everyone: false, here: false },
  live: async () => ({ generation: "Z2VuZXJhdGlvbg", mls: "bWxzLXJlY29yZDI" }) });
writeFileSync(new URL("./text_vectors.json", import.meta.url), JSON.stringify({
  channelId, epoch, secret: b64(secret), textKey: b64(textKey), filesKey: b64(filesKey),
  sender: { bundle: sender.bundle, secrets: secrets(sender) },
  recipient: { bundle: recipient.bundle, secrets: secrets(recipient) },
  other: other.bundle,
  commit,
  messages: [
    { author: 7, sealed: legacy.sealed, uid: legacy.uid, body: "legacy archive" },
    { author: 7, sealed: live.sealed, uid: live.uid, body: "héllo \"live\" ✓" },
    { author: 7, sealed: mentions.sealed, uid: mentions.uid, body: "hi @sam", mentions: true },
  ],
}, null, 1) + "\n");
