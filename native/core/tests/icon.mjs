// The server's own icon (feature server.icon) between three native desktop
// cores, through the native server (Voice Server 1.10.0). Run like
// community.mjs, in a disposable Secret Service session:
//   node native/core/tests/icon.mjs <invid-control> <icon_probe>
// INVID_VOICE_SERVER_DIR names the server checkout.
import assert from "node:assert/strict";
import { run } from "./kit.mjs";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node icon.mjs <invid-control> <icon_probe>");
await run({ program, probe, permission: "server.manage", clients: [11, 12, 14], steps: [
  ["Set", "Someone who may manage the server set its icon; everyone was told, fetched it and kept it"],
  ["Replaced", "An admin replaced it, and every copy with it"],
  ["Refused", "A member without the permission could neither set nor remove it"],
  ["Removed", "It was removed for everyone"],
] });
console.log("Native server icon checks passed");
