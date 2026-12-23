// Priority speakers (feature voice.priority) between two native desktop
// cores, through the native server (Voice Server 1.7.0). Run like
// community.mjs, in a disposable Secret Service session:
//   node native/core/tests/priority.mjs <invid-control> <priority_probe>
// INVID_VOICE_SERVER_DIR names the server checkout.
import assert from "node:assert/strict";
import { run } from "./kit.mjs";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node priority.mjs <invid-control> <priority_probe>");
await run({ program, probe, permission: "voice.priority", steps: [
  ["Held", "Both clients showed a priority speaker while the key was held"],
  ["Let go", "Letting go ended it while the request queue was full"],
  ["Talked", "With push to talk the key opened the microphone too"],
  ["Muted", "A mute ended it, and unmuting did not bring it back"],
  ["Moved", "So did another channel, where the key worked again"],
  ["Refused", "Without the permission it ended, and the key only talked"],
] });
console.log("Native priority speaker checks passed");
