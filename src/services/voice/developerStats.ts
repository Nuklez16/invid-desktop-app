// Developer statistics: the voice engine's figures in words, with units and
// a warning where a value points at trouble. The figures come from
// `mediaFigures()` (numbers only); docs/frontend/README.md explains each.

import { onLinux } from "../../app/platform.ts";
export interface StatLine {
  key: string;
  label: string;
  value: string;
  /** What the figure means, for its tooltip. */
  hint: string;
  /** The value is outside what a healthy connection shows. */
  warn: boolean;
}

const lossPercent = (lost: number, total: number) => (total > 0 ? (lost / total) * 100 : 0);
const percentText = (value: number) => `${value < 10 ? value.toFixed(1) : Math.round(value)}%`;
const yesNo = (value: number) => (value ? "Yes" : "No");

/** The figures, in a fixed order, those that are present. */
export function describeStats(figures: Record<string, number>): StatLine[] {
  const lines: StatLine[] = [];
  const has = (key: string) => typeof figures[key] === "number" && Number.isFinite(figures[key]);
  const add = (key: string, label: string, value: string, hint: string, warn = false) => lines.push({ key, label, value, hint, warn });

  if (has("rttMs")) add("rttMs", "Round trip", `${figures.rttMs} ms`, "Time for a packet to reach the server and come back (QUIC's estimate).", figures.rttMs > 150);
  if (has("jitterTargetMs")) add("jitterTargetMs", "Jitter buffer", `${figures.jitterTargetMs} ms`, "How far behind live this app plays others, to smooth out uneven arrival. Highest across speakers. Grows when packets arrive unevenly.", figures.jitterTargetMs > 80);
  if (has("frameMs")) add("frameMs", "Packet length", `${figures.frameMs} ms`, "Audio in each voice packet.");
  if (has("voiceBitrate")) add("voiceBitrate", "Voice bitrate", figures.voiceBitrate ? `${Math.round(figures.voiceBitrate / 1000)} kbps` : "Microphone closed", "The channel's bitrate while your microphone is sending.");
  if (has("fecLossPercent")) add("fecLossPercent", "Loss protection", percentText(figures.fecLossPercent), "The loss the encoder protects against with in-band FEC: your recent upload loss, rising at once and easing off over about five seconds.", figures.fecLossPercent > 10);
  if (has("packetsSent")) {
    const loss = lossPercent(figures.lostSent ?? 0, figures.packetsSent);
    add("packetsSent", "Packets sent", `${figures.packetsSent.toLocaleString()} (${percentText(loss)} lost)`, "All packets this connection sent, and those the server never acknowledged.", loss > 5);
  }
  if (has("packetsReceived")) {
    const total = figures.packetsReceived + (figures.lostReceived ?? 0);
    const loss = lossPercent(figures.lostReceived ?? 0, total);
    add("packetsReceived", "Packets received", `${figures.packetsReceived.toLocaleString()} (${percentText(loss)} lost)`, "Packets from the server, and those it reports lost on the way here.", loss > 5);
  }
  if (has("concealmentRequests")) add("concealmentRequests", "Concealed frames", figures.concealmentRequests.toLocaleString(), "Frames that were late or missing and were filled in by the decoder, in total since you joined. A steady climb means choppy audio.");
  if (has("maxAudioTickUs")) add("maxAudioTickUs", "Slowest audio tick", `${(figures.maxAudioTickUs / 1000).toFixed(1)} ms`, "The longest the engine took for one audio tick in the last second. Each tick has 5 ms; more than about 4 ms risks gaps.", figures.maxAudioTickUs > 4000);
  if (has("lateTicks")) add("lateTicks", "Late ticks", `${figures.lateTicks} a second`, "Audio ticks in the last second that came late and caught up on missed blocks. A few are normal; many mean the system's timer is coarse or the computer is busy.", figures.lateTicks > 50);
  if (has("mostBlocksPerTick")) add("mostBlocksPerTick", "Most blocks in one tick", String(figures.mostBlocksPerTick), "The most 5 ms audio blocks one tick had to catch up on in the last second. 1 is on time; 3 matches a 15.6 ms timer.", figures.mostBlocksPerTick > 4);
  // Linux timers are always fine-grained, so that line is Windows' alone.
  if (has("timer1ms") && !onLinux) add("timer1ms", "1 ms timers", yesNo(figures.timer1ms), "Whether Windows granted this app 1 ms timer resolution while in voice.", !figures.timer1ms);
  if (has("audioPriority"))
    add(
      "audioPriority",
      onLinux ? "Audio priority (RTKit)" : "Audio priority (MMCSS)",
      yesNo(figures.audioPriority),
      onLinux
        ? "Whether RTKit raised the voice worker's priority. Off when RTKit isn't installed or running."
        : "Whether Windows' Multimedia Class Scheduler took the voice worker. Off if the service is disabled.",
      !figures.audioPriority,
    );
  return lines;
}
