// A server's name and default name colour (feature server.update) between
// three native desktop cores, through the native server (later than Voice
// Server 1.10.0). Run like community.mjs, in a disposable Secret Service
// session:
//   node native/core/tests/server_update.mjs <invid-control> <server_update_probe>
// INVID_VOICE_SERVER_DIR names the server checkout.
import assert from "node:assert/strict";
import { run } from "./kit.mjs";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node server_update.mjs <invid-control> <server_update_probe>");
await run({ program, probe, permission: "server.manage", clients: [11, 12, 14], steps: [
  ["Renamed", "Someone who may manage the server renamed it and everyone was told"],
  ["Coloured", "The default name colour was set and taken away for everyone"],
  ["Refused: You don't have permission to do that.", "A name too long, and a member without the permission, were refused"],
  ["Slowed", "Past ten changes a minute the server said when to try again"],
] });
console.log("Native server update checks passed");
