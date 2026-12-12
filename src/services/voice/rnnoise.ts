// RNNoise background-noise removal for the microphone, run as an AudioWorklet
// (@sapphi-red/web-noise-suppressor). The wasm is fetched and checked once and
// shared by every node; the worklet module is added once per audio context.
// Anything going wrong marks RNNoise unavailable for the rest of the session,
// and the browser's own noise suppression is used instead.

import { loadRnnoise, RnnoiseWorkletNode } from "@sapphi-red/web-noise-suppressor";
import workletUrl from "@sapphi-red/web-noise-suppressor/rnnoiseWorklet.js?url";
import wasmUrl from "@sapphi-red/web-noise-suppressor/rnnoise.wasm?url";
import simdUrl from "@sapphi-red/web-noise-suppressor/rnnoise_simd.wasm?url";

/** RNNoise works on 48 kHz audio only. */
export const RNNOISE_SAMPLE_RATE = 48_000;

let binary: Promise<ArrayBuffer | null> | undefined;
let wasm: ArrayBuffer | null = null;
const modules = new WeakMap<BaseAudioContext, Promise<boolean>>();
const ready = new WeakSet<BaseAudioContext>();
let broken = false;

/** Gives up on RNNoise for this session, so the browser's noise suppression is used instead. */
export function rnnoiseFailed(reason: unknown): void {
  if (!broken) console.warn("RNNoise noise suppression is unavailable; using the browser's own instead.", reason);
  broken = true;
}

function loadWasm(): Promise<ArrayBuffer | null> {
  binary ??= (async () => {
    try {
      const bytes = await loadRnnoise({ url: wasmUrl, simdUrl });
      // Compiled here as well, where a failure can be seen: inside the
      // worklet it would only leave the microphone silent.
      await WebAssembly.compile(bytes);
      return (wasm = bytes);
    } catch (failure) {
      rnnoiseFailed(failure);
      return null;
    }
  })();
  return binary;
}

/** Loads what RNNoise needs to run in this context. Resolves whether it can. */
export function prepareRnnoise(context: BaseAudioContext): Promise<boolean> {
  if (broken) return Promise.resolve(false);
  if (context.sampleRate !== RNNOISE_SAMPLE_RATE) {
    rnnoiseFailed(`the audio context runs at ${context.sampleRate} Hz`);
    return Promise.resolve(false);
  }
  let loading = modules.get(context);
  if (!loading) {
    loading = (async () => {
      try {
        const [bytes] = await Promise.all([loadWasm(), context.audioWorklet.addModule(workletUrl)]);
        if (!bytes) return false;
        ready.add(context);
        return true;
      } catch (failure) {
        rnnoiseFailed(failure);
        return false;
      }
    })();
    modules.set(context, loading);
  }
  return loading.then((ok) => ok && !broken);
}

/** Whether RNNoise has been prepared for this context and still works. */
export function rnnoiseReady(context: BaseAudioContext | undefined): boolean {
  return !broken && !!context && !!wasm && ready.has(context);
}

/** A mono RNNoise node in a prepared context, or null when there cannot be one. */
export function createRnnoiseNode(context: AudioContext): RnnoiseWorkletNode | null {
  if (!rnnoiseReady(context) || !wasm) return null;
  try {
    const node = new RnnoiseWorkletNode(context, { maxChannels: 1, wasmBinary: wasm });
    // Mixed down to one channel going in, so one channel comes out.
    node.channelCount = 1;
    node.channelCountMode = "explicit";
    node.channelInterpretation = "speakers";
    return node;
  } catch (failure) {
    rnnoiseFailed(failure);
    return null;
  }
}
