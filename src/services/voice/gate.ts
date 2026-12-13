// Native settings loopback on desktop, AudioWorklet in browser preview.
// Neither has a network sender.
import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { resolveAudio } from "./audioDevices";
import url from "./gate.worklet.ts?worker&url";
import { rmsOf } from "./levels";
import type { VoicePrefs } from "./prefs";
import { createRnnoiseNode, prepareRnnoise, rnnoiseFailed, RNNOISE_SAMPLE_RATE } from "./rnnoise";

export function captureKey(prefs: VoicePrefs): string {
  return [prefs.inputId, prefs.noiseSuppression, prefs.echoCancellation, prefs.autoGainControl].join("|");
}

export function micReason(failure: unknown): string {
  const name = (failure as DOMException)?.name;
  if (name === "NotAllowedError") return "Microphone access was refused. Allow it for Invid Desktop in your system settings.";
  if (name === "NotFoundError" || name === "OverconstrainedError") return "Choose an available microphone in Voice audio.";
  return "Check your microphone in Voice audio and try again.";
}

interface GateEvents {
  activity(speaking: boolean, open: boolean, level: number): void;
  failed(reason: unknown): void;
  retryWithBrowser(): void;
}

export class Gate {
  private id?: string;
  private devices?: { inputId: string; outputId: string };
  private options(prefs: VoicePrefs, held: boolean, allowed: boolean) {
    const { transmit, sensitivity, autoSensitivity, voiceReleaseMs, pttReleaseMs, outputVolume, echoCancellation, autoGainControl, noiseSuppression } = prefs;
    return { ...this.devices, transmit, sensitivity, autoSensitivity, voiceReleaseMs, pttReleaseMs, outputVolume, echoCancellation, autoGainControl, noiseSuppression, held, allowed };
  }
  private context?: AudioContext;
  private raw?: MediaStreamTrack;
  private node?: AudioWorkletNode;
  private denoiser?: ReturnType<typeof createRnnoiseNode>;
  private monitor?: GainNode;
  private probe?: number;
  private revision = 0;
  private stopped = false;

  constructor(private readonly events: GateEvents) {}

  async start(prefs: VoicePrefs): Promise<void> {
    if (isTauri()) {
      const { input, output } = await resolveAudio(prefs.inputId, prefs.outputId);
      if (this.stopped) return;
      if (input === null || output === null) throw new DOMException("Device unavailable", "NotFoundError");
      this.devices = { inputId: input, outputId: output };
      const id = this.id = crypto.randomUUID();
      const events = new Channel<[boolean, boolean, number] | null>();
      events.onmessage = (sample) => {
        if (this.stopped) return;
        if (!sample) this.fail("Monitor stopped");
        else this.events.activity(...sample);
      };
      await invoke("voice_monitor_start", { id, events, options: this.options(prefs, false, false) });
      if (this.stopped) await invoke("voice_monitor", { id, options: null });
      return;
    }
    try {
      this.context = new AudioContext({ latencyHint: "interactive", sampleRate: RNNOISE_SAMPLE_RATE });
    } catch {
      this.context = new AudioContext({ latencyHint: "interactive" });
    }
    const context = this.context;
    const resume = context.resume();
    const timeout = window.setTimeout(() => this.fail("Audio did not start"), 5000);
    let denoise: boolean;
    try {
      [denoise] = await Promise.all([
        prefs.noiseSuppression ? prepareRnnoise(context) : false,
        context.audioWorklet.addModule(url),
        resume,
      ]);
    } finally {
      window.clearTimeout(timeout);
    }
    if (this.stopped) return;
    const node = this.node = new AudioWorkletNode(context, "invid-gate", {
      channelCount: 1, channelCountMode: "explicit", outputChannelCount: [1],
    });
    node.onprocessorerror = () => this.fail("Microphone processing stopped");
    node.port.onmessage = ({ data }) => {
      if (!this.stopped && data.revision === this.revision) this.events.activity(data.speaking, data.open, data.level);
    };
    context.onstatechange = () => {
      if (context.state !== "running") this.fail("Audio was interrupted");
    };
    if (denoise) this.denoiser = createRnnoiseNode(context);
    const stream = await navigator.mediaDevices.getUserMedia({ audio: {
      deviceId: prefs.inputId ? { exact: prefs.inputId } : undefined,
      echoCancellation: prefs.echoCancellation,
      noiseSuppression: prefs.noiseSuppression && !this.denoiser,
      autoGainControl: prefs.autoGainControl,
    } });
    const [raw] = stream.getAudioTracks();
    if (this.stopped) return raw.stop();
    this.raw = raw;
    raw.onended = () => this.fail("Microphone disconnected");
    const source = context.createMediaStreamSource(stream);
    if (this.denoiser) {
      this.denoiser.onprocessorerror = () => this.fallback();
      source.connect(this.denoiser).connect(node);
      this.checkDenoiser(context, source, this.denoiser);
    } else source.connect(node);
    const sink = (context as AudioContext & { setSinkId?: (id: string) => Promise<void> }).setSinkId;
    if (sink && prefs.outputId) await sink.call(context, prefs.outputId);
    if (this.stopped) return;
    this.monitor = context.createGain();
    node.connect(this.monitor).connect(context.destination);
    if (context.state !== "running" || raw.readyState !== "live") this.fail("Audio interrupted");
  }

  configure(prefs: VoicePrefs, held: boolean, allowed: boolean): void {
    if (this.stopped) return;
    if (this.id) {
      void invoke("voice_monitor", { id: this.id, options: this.options(prefs, held, allowed) }).catch((error) => this.fail(error));
      return;
    }
    if (!this.node) return;
    if (this.monitor) this.monitor.gain.value = prefs.outputVolume;
    const { transmit, sensitivity, autoSensitivity, voiceReleaseMs, pttReleaseMs } = prefs;
    this.node.port.postMessage({
      transmit, sensitivity, autoSensitivity, voiceReleaseMs, pttReleaseMs, held, allowed,
      revision: ++this.revision, meter: !!this.monitor,
    });
  }

  // RNNoise can silently fail while loading its wasm. Retire both analysers
  // as soon as it produces sound, or restart with browser suppression.
  private checkDenoiser(context: AudioContext, source: AudioNode, denoiser: AudioNode): void {
    const before = context.createAnalyser();
    const after = context.createAnalyser();
    before.fftSize = after.fftSize = 512;
    source.connect(before);
    denoiser.connect(after);
    const samples = new Float32Array(512);
    let silent = 0;
    this.probe = window.setInterval(() => {
      if (rmsOf(before, samples) < 0.001) return;
      if (!rmsOf(after, samples)) {
        if (++silent >= 6) this.fallback();
        return;
      }
      source.disconnect(before);
      denoiser.disconnect(after);
      window.clearInterval(this.probe);
    }, 250);
  }

  private fallback(): void {
    if (this.stopped) return;
    rnnoiseFailed("Microphone noise removal stopped");
    this.stop();
    this.events.retryWithBrowser();
  }

  private fail(reason: unknown): void {
    if (this.stopped) return;
    this.stop();
    this.events.failed(reason);
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    if (this.id) void invoke("voice_monitor", { id: this.id, options: null }).catch(() => undefined);
    this.raw?.stop();
    window.clearInterval(this.probe);
    this.node?.disconnect();
    this.node?.port.close();
    this.denoiser?.destroy();
    void this.context?.close().catch(() => undefined);
  }
}
