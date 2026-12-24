// Recording a voice channel (feature voice.record) between two native
// desktop cores, through the native server (Voice Server 1.7.0). Run like
// community.mjs, in a disposable Secret Service session:
//   node native/core/tests/record.mjs <invid-control> <peer> <record_probe>
// INVID_VOICE_SERVER_DIR names the server checkout; `peer` is its example.
import assert from "node:assert/strict";
import { run } from "./kit.mjs";

const [, , program, peer, probe] = process.argv;
assert(program && peer && probe, "usage: node record.mjs <invid-control> <peer> <record_probe>");
let leave;
await run({ program, probe, permission: "voice.record", steps: [
  ["Allowed", "Recording is offered in a voice channel with the permission, and refused outside one"],
  ["Recorded", "Both clients showed the recording and logged it, and stopping it kept a whole file"],
  ["Left", "Changing channel ended the recording and kept its file"],
  ["Permission", "Losing the permission ended it, and another was refused"],
  ["Old app in", async server => { leave = await server.old(peer, 14, server.channels[0]); }],
  ["Old app out", () => leave()],
  ["Notice", "Someone with an older app ended it, and the refusal named them"],
  ["Stop the server", server => server.stop()],
  ["Lost", "A lost connection ended it and kept its file"],
] });
console.log("Native recording checks passed");
