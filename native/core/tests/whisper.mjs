// Whispers (feature voice.whisper) between three native desktop cores,
// through the native server (Voice Server 1.7.0), judged by the sound each
// engine plays. Run like community.mjs, in a disposable Secret Service
// session:
//   node native/core/tests/whisper.mjs <invid-control> <whisper_probe>
// The probe needs the test-audio feature. INVID_VOICE_SERVER_DIR names the
// server checkout.
import assert from "node:assert/strict";
import { run } from "./kit.mjs";

const [, , program, probe] = process.argv;
assert(program && probe, "usage: node whisper.mjs <invid-control> <whisper_probe>");
await run({ program, probe, permission: "voice.whisper", clients: [12, 14, 11], steps: [
  ["Same channel", "A whisper was played to its target alone, and its channel heard nothing of it or the whisperer"],
  ["Other channel", "It reached the same person in another channel"],
  ["New key", "Someone coming into voice was reached without letting go of the key"],
  ["Cut off", "Someone taken off the list heard nothing more, while the other still did"],
  ["Muted", "A mute ended it: neither the target nor the channel heard anything until the key was let go"],
  ["Forbidden", "Someone without the permission was refused, and neither target nor channel heard them"],
  ["No whispers", "Someone who takes no whispers was not whispered to and played nothing"],
  ["Lost", "Without the role any more the whisper ended, and the channel did not hear it instead"],
] });
console.log("Native whisper checks passed");
