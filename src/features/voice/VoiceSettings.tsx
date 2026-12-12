// Voice settings, in the sections TeamSpeak's options have: Capture (the
// microphone and when it transmits), Playback, Sounds (the sound pack),
// Notifications (the connected server's, and the mention sound) and
// Hotkeys. Changes are saved as they are made and apply at once, in a
// channel or out of one.

import { useEffect, useRef, useState } from "preact/hooks";
import { toastError } from "../../components/toast";
import { Dialog, Icon, IconButton } from "../../components/ui";
import { loadVoicePrefs, saveVoicePrefs, type Hotkey, type TransmitMode, type VoicePrefs } from "../../services/voice/bookmarks";
import { useVoice, type VoiceClient } from "../../services/voice/client";
import { HOTKEY_ACTIONS, isBareKey, keysLabel, keysOf } from "../../services/voice/hotkeys";
import { decibels, rmsOf } from "../../services/voice/levels";
import {
  loadServerNotifyPrefs, onServerNotifyPrefs, SERVER_NOTIFY_LEVELS, updateServerNotifyPrefs, type ServerNotifyLevel, type ServerNotifyPrefs,
} from "../../services/voice/notifications";
import { BUILT_IN_PACKS, QUIET_BY_DEFAULT, customPacks, importPack, playMentionSound, playSound, removePack, SOUND_EVENTS, soundOff, type CustomPack } from "../../services/voice/sounds";

type Section = "capture" | "playback" | "sounds" | "notifications" | "hotkeys" | "away";
const SECTIONS: { id: Section; label: string; icon: string }[] = [
  { id: "capture", label: "Capture", icon: "mic" },
  { id: "playback", label: "Playback", icon: "volume_up" },
  { id: "sounds", label: "Sounds", icon: "music_note" },
  { id: "notifications", label: "Notifications", icon: "notifications" },
  { id: "hotkeys", label: "Hotkeys", icon: "keyboard" },
  { id: "away", label: "Away", icon: "schedule" },
];

/** The quietest and loudest levels the meter and the sensitivity slider span, in dBFS. */
const METER_MIN = -70;
const METER_MAX = 0;
const meterPercent = (db: number) => Math.min(100, Math.max(0, ((db - METER_MIN) / (METER_MAX - METER_MIN)) * 100));

function useDevices(): MediaDeviceInfo[] {
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  useEffect(() => {
    const load = () => void navigator.mediaDevices?.enumerateDevices().then(setDevices, () => undefined);
    load();
    navigator.mediaDevices?.addEventListener("devicechange", load);
    return () => navigator.mediaDevices?.removeEventListener("devicechange", load);
  }, []);
  return devices;
}

export function VoiceSettings({ voice, onClose }: { voice: VoiceClient; onClose: () => void }) {
  const state = useVoice(voice);
  const [section, setSection] = useState<Section>("capture");
  const [prefs, setPrefs] = useState<VoicePrefs>(loadVoicePrefs);
  const change = (patch: Partial<VoicePrefs>) => {
    // Read again first: a hotkey may have changed a setting while this is open.
    const next = { ...loadVoicePrefs(), ...patch };
    setPrefs(next);
    saveVoicePrefs(next);
  };
  const devices = useDevices();
  const shared = { prefs, change, devices };

  return (
    <Dialog title="Voice settings" onClose={onClose} footer={<button type="button" class="button button--primary" onClick={onClose}>Done</button>}>
      <div class="vsettings">
        <div class="vsettings__tabs" role="tablist" aria-label="Settings sections">
          {SECTIONS.map((item) => (
            <button
              type="button"
              role="tab"
              key={item.id}
              id={`vsettings-tab-${item.id}`}
              aria-selected={section === item.id}
              aria-controls="vsettings-panel"
              class={`vsettings__tab${section === item.id ? " is-active" : ""}`}
              onClick={() => setSection(item.id)}
            >
              <Icon name={item.icon} size={18} />{item.label}
            </button>
          ))}
        </div>
        <div class="vsettings__panel voice-form" role="tabpanel" id="vsettings-panel" aria-labelledby={`vsettings-tab-${section}`}>
          {section === "capture" && <Capture {...shared} onHotkeys={() => setSection("hotkeys")} />}
          {section === "playback" && <Playback {...shared} />}
          {section === "sounds" && <Sounds {...shared} />}
          {section === "notifications" && <Notifications {...shared} server={state.phase !== "idle" ? state.server : undefined} />}
          {section === "hotkeys" && <Hotkeys {...shared} failed={state.hotkeysFailed} connected={state.phase === "connected"} />}
          {section === "away" && <Away {...shared} />}
        </div>
      </div>
    </Dialog>
  );
}

interface SectionProps {
  prefs: VoicePrefs;
  change: (patch: Partial<VoicePrefs>) => void;
  devices: MediaDeviceInfo[];
}

const deviceOptions = (devices: MediaDeviceInfo[], kind: MediaDeviceKind, fallback: string) => devices
  .filter((device) => device.kind === kind && device.deviceId && device.deviceId !== "default" && device.deviceId !== "communications")
  .map((device, index) => <option key={device.deviceId} value={device.deviceId}>{device.label || `${fallback} ${index + 1}`}</option>);

function Switch({ checked, label, hint, onChange }: { checked: boolean; label: string; hint?: string; onChange: (checked: boolean) => void }) {
  return (
    <label class="switch">
      <input type="checkbox" role="switch" checked={checked} onChange={(event) => onChange(event.currentTarget.checked)} />
      <span class="switch__track" />
      <span class="switch__text"><span>{label}</span>{hint && <small>{hint}</small>}</span>
    </label>
  );
}

/**
 * The microphone, opened here for the test: its level for the meter, and
 * the person's own voice played back to them as the channel would hear it.
 */
function useMicTest(prefs: VoicePrefs) {
  const [testing, setTesting] = useState(false);
  const [level, setLevel] = useState(METER_MIN);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState("");
  const current = useRef(prefs);
  current.current = prefs;
  const capture = [prefs.inputId, prefs.noiseSuppression, prefs.echoCancellation, prefs.autoGainControl, prefs.outputId].join("|");

  useEffect(() => {
    if (!testing) return undefined;
    let stopped = false;
    let stream: MediaStream | undefined;
    let context: AudioContext | undefined;
    let timer: number | undefined;
    setError("");
    void (async () => {
      try {
        stream = await navigator.mediaDevices.getUserMedia({
          audio: {
            deviceId: prefs.inputId ? { exact: prefs.inputId } : undefined,
            noiseSuppression: prefs.noiseSuppression,
            echoCancellation: prefs.echoCancellation,
            autoGainControl: prefs.autoGainControl,
          },
        });
        if (stopped) return stream.getTracks().forEach((track) => track.stop());
        context = new AudioContext({ latencyHint: "interactive" });
        const sink = (context as AudioContext & { setSinkId?: (id: string) => Promise<void> }).setSinkId;
        if (sink && prefs.outputId) await sink.call(context, prefs.outputId).catch(() => undefined);
        const source = context.createMediaStreamSource(stream);
        const analyser = context.createAnalyser();
        analyser.fftSize = 1024;
        const samples = new Float32Array(new ArrayBuffer(analyser.fftSize * 4));
        // Played back only while it would transmit, so the test sounds like the channel.
        const gate = context.createGain();
        gate.gain.value = 0;
        source.connect(analyser);
        source.connect(gate).connect(context.destination);
        let loudAt = -Infinity;
        let wasOpen = false;
        timer = window.setInterval(() => {
          const db = decibels(rmsOf(analyser, samples));
          const now = performance.now();
          const { transmit, sensitivity } = current.current;
          if (db >= sensitivity) loudAt = now;
          const isOpen = transmit !== "voice" || now - loudAt < 350;
          if (isOpen !== wasOpen) {
            wasOpen = isOpen;
            gate.gain.setTargetAtTime(isOpen ? current.current.outputVolume : 0, context!.currentTime, 0.01);
            setOpen(isOpen);
          }
          setLevel(Math.max(METER_MIN, db));
        }, 40);
      } catch (failure) {
        if (stopped) return;
        const name = (failure as DOMException)?.name;
        setError(name === "NotAllowedError" ? "Microphone access was refused. Allow it for Invid Desktop in your system settings."
          : name === "NotFoundError" || name === "OverconstrainedError" ? "That microphone was not found."
            : "The microphone could not be opened.");
        setTesting(false);
      }
    })();
    return () => {
      stopped = true;
      window.clearInterval(timer);
      stream?.getTracks().forEach((track) => track.stop());
      void context?.close().catch(() => undefined);
      setLevel(METER_MIN);
      setOpen(false);
    };
  }, [testing, capture]);

  return { testing, setTesting, level, open, error };
}

function Capture({ prefs, change, devices, onHotkeys }: SectionProps & { onHotkeys: () => void }) {
  const test = useMicTest(prefs);
  const talkKey = prefs.hotkeys.find((hotkey) => hotkey.action === "ptt" && hotkey.keys);
  const modes: { id: TransmitMode; label: string; hint: string }[] = [
    { id: "voice", label: "Voice activation", hint: "Transmits when you speak above the level below." },
    { id: "ptt", label: "Push to talk", hint: "Transmits only while you hold a key." },
    { id: "continuous", label: "Continuous", hint: "Always transmits while you are unmuted." },
  ];
  return (
    <>
      <div class="field">
        <label for="voice-input">Microphone</label>
        <select id="voice-input" class="input input--lg" value={prefs.inputId} onChange={(event) => change({ inputId: event.currentTarget.value })}>
          <option value="">System default</option>
          {deviceOptions(devices, "audioinput", "Microphone")}
        </select>
      </div>

      <fieldset class="vsettings__group">
        <legend>Transmit</legend>
        <div class="vmodes" role="radiogroup" aria-label="When the microphone transmits">
          {modes.map((mode) => (
            <label class={`vmode${prefs.transmit === mode.id ? " is-active" : ""}`} key={mode.id}>
              <input type="radio" name="voice-transmit" checked={prefs.transmit === mode.id} onChange={() => change({ transmit: mode.id })} />
              <span><strong>{mode.label}</strong><small>{mode.hint}</small></span>
            </label>
          ))}
        </div>

        {prefs.transmit === "voice" && (
          <div class="field">
            <label for="voice-sensitivity">Voice activation level: {prefs.sensitivity} dB</label>
            <div class="vmeter">
              <div
                class={`vmeter__bar${test.open ? " is-open" : ""}`}
                role="meter"
                aria-label="Microphone level"
                aria-valuemin={METER_MIN}
                aria-valuemax={METER_MAX}
                aria-valuenow={Math.round(test.level)}
                aria-valuetext={test.testing ? `${Math.round(test.level)} dB` : "Not testing"}
              >
                <span class="vmeter__level" style={{ width: `${meterPercent(test.level)}%` }} />
                <span class="vmeter__mark" style={{ left: `${meterPercent(prefs.sensitivity)}%` }} />
              </div>
              <input
                id="voice-sensitivity"
                type="range"
                min={METER_MIN}
                max={METER_MAX}
                step={1}
                value={prefs.sensitivity}
                onInput={(event) => change({ sensitivity: Number(event.currentTarget.value) })}
              />
            </div>
            <small class="voice-form__hint">Speech should pass the marker and background noise should stay below it. Begin the test to see your level.</small>
          </div>
        )}

        {prefs.transmit === "ptt" && (
          <>
            <div class="vsettings__row">
              <span>Push-to-talk key: <strong>{talkKey ? keysLabel(talkKey.keys) : "not set"}</strong></span>
              <button type="button" class="button button--sm" onClick={onHotkeys}>{talkKey ? "Change in Hotkeys" : "Set a key in Hotkeys"}</button>
            </div>
            {!talkKey && <div class="alert alert--info" role="status">Nobody will hear you until a push-to-talk key is set.</div>}
            <div class="field">
              <label for="voice-release">Keep transmitting after release: {prefs.pttReleaseMs} ms</label>
              <input id="voice-release" type="range" min={0} max={1000} step={50} value={prefs.pttReleaseMs} onInput={(event) => change({ pttReleaseMs: Number(event.currentTarget.value) })} />
            </div>
          </>
        )}
      </fieldset>

      <fieldset class="vsettings__group">
        <legend>Test</legend>
        <div class="vsettings__row">
          <span class="vsettings__lamp" data-on={test.open}>
            {test.testing ? (test.open ? "Transmitting: you should hear yourself" : "Not transmitting") : "Hear yourself as the channel would. Use headphones, or it will echo."}
          </span>
          <button type="button" class={`button button--sm${test.testing ? "" : " button--primary"}`} aria-pressed={test.testing} onClick={() => test.setTesting(!test.testing)}>
            {test.testing ? "Stop test" : "Begin test"}
          </button>
        </div>
        {test.error && <div class="alert alert--danger" role="alert">{test.error}</div>}
      </fieldset>

      <fieldset class="vsettings__group">
        <legend>Processing</legend>
        <Switch checked={prefs.noiseSuppression} label="Remove background noise" hint="Uses RNNoise to filter out keyboards, fans and other background noise." onChange={(noiseSuppression) => change({ noiseSuppression })} />
        <Switch checked={prefs.echoCancellation} label="Echo cancellation" hint="Stops your speakers feeding back into your microphone." onChange={(echoCancellation) => change({ echoCancellation })} />
        <Switch checked={prefs.autoGainControl} label="Automatic gain" hint="Evens out your volume as you move closer to or further from the microphone." onChange={(autoGainControl) => change({ autoGainControl })} />
      </fieldset>
    </>
  );
}

const percentLabel = (value: number) => `${Math.round(value * 100)}%`;

function Playback({ prefs, change, devices }: SectionProps) {
  return (
    <>
      <div class="field">
        <label for="voice-output">Speakers</label>
        <select id="voice-output" class="input input--lg" value={prefs.outputId} onChange={(event) => change({ outputId: event.currentTarget.value })}>
          <option value="">System default</option>
          {deviceOptions(devices, "audiooutput", "Speakers")}
        </select>
      </div>
      <div class="field">
        <label for="voice-volume">Voice volume: {percentLabel(prefs.outputVolume)}</label>
        <input id="voice-volume" type="range" min={0} max={1} step={0.05} value={prefs.outputVolume} onInput={(event) => change({ outputVolume: Number(event.currentTarget.value) })} />
        <small class="voice-form__hint">Everyone in the channel and their screen shares. Right-click a person to turn only them down.</small>
      </div>
      <div class="field">
        <label for="voice-sound-volume">Sound pack volume: {percentLabel(prefs.soundVolume)}</label>
        <input id="voice-sound-volume" type="range" min={0} max={1} step={0.05} value={prefs.soundVolume} onInput={(event) => change({ soundVolume: Number(event.currentTarget.value) })} />
      </div>
      <div class="vsettings__row">
        <span>Check that the speakers above are the ones you hear.</span>
        <button type="button" class="button button--sm" onClick={() => playSound("connected", true)}><Icon name="volume_up" size={18} />Play test sound</button>
      </div>
    </>
  );
}

function Sounds({ prefs, change }: SectionProps) {
  const [packs, setPacks] = useState<CustomPack[]>([]);
  const picker = useRef<HTMLInputElement>(null);
  useEffect(() => void customPacks().then(setPacks), []);
  const custom = packs.find((pack) => `custom:${pack.id}` === prefs.soundPack);

  async function add(files: FileList | null) {
    if (!files?.length) return;
    try {
      const pack = await importPack(Array.from(files));
      setPacks(await customPacks());
      change({ soundPack: `custom:${pack.id}` });
    } catch (failure) {
      toastError("Couldn't add the sound pack", failure);
    }
  }

  async function remove(pack: CustomPack) {
    await removePack(pack.id).catch(() => undefined);
    setPacks(await customPacks());
    change({ soundPack: "tones" });
  }

  const off = prefs.soundPack === "off";
  const allOn = SOUND_EVENTS.every((event) => !soundOff(prefs.soundsOff, event.id));
  // Lists what differs from each event's default, as soundOff reads it.
  const everyEvent = (on: boolean) => SOUND_EVENTS.filter((event) => QUIET_BY_DEFAULT.includes(event.id) === on).map((event) => event.id);

  return (
    <>
      <div class="field">
        <label for="voice-pack">Sound pack</label>
        <div class="vsettings__row">
          <select id="voice-pack" class="input input--lg" value={prefs.soundPack} onChange={(event) => change({ soundPack: event.currentTarget.value })}>
            {BUILT_IN_PACKS.map((pack) => <option key={pack.id} value={pack.id}>{pack.name}</option>)}
            {packs.map((pack) => <option key={pack.id} value={`custom:${pack.id}`}>{pack.name}</option>)}
          </select>
          <button
            type="button"
            class="button button--sm"
            title="Choose a folder of audio files named after the events, such as mic_muted.wav. Events without a file use the tone."
            onClick={() => picker.current?.click()}
          >
            <Icon name="add" size={18} />Add pack
          </button>
          {custom && <IconButton icon="delete" label={`Remove ${custom.name}`} size="md" onClick={() => void remove(custom)} />}
        </div>
        <input
          ref={picker}
          type="file"
          multiple
          hidden
          aria-label="Choose a sound pack folder"
          {...{ webkitdirectory: true }}
          onChange={(event) => { void add(event.currentTarget.files); event.currentTarget.value = ""; }}
        />
      </div>

      <div class="vsettings__row">
        <span>Sound events</span>
        <button type="button" class="button button--sm" disabled={off} onClick={() => change({ soundsOff: everyEvent(!allOn) })}>
          {allOn ? "Switch all off" : "Switch all on"}
        </button>
      </div>
      <ul class={`vsounds${off ? " is-off" : ""}`} aria-label="Sound events">
        {SOUND_EVENTS.map((event) => {
          const on = !soundOff(prefs.soundsOff, event.id);
          const toggled = prefs.soundsOff.includes(event.id) ? prefs.soundsOff.filter((id) => id !== event.id) : [...prefs.soundsOff, event.id];
          return (
            <li key={event.id}>
              <label class="switch">
                <input type="checkbox" role="switch" checked={on && !off} disabled={off} onChange={() => change({ soundsOff: toggled })} />
                <span class="switch__track" />
                <span class="switch__text"><span>{event.label}</span><small><code>{event.id}</code></small></span>
              </label>
              {!off && <IconButton icon="play_arrow" label={`Play: ${event.label}`} size="md" onClick={() => playSound(event.id, true)} />}
            </li>
          );
        })}
      </ul>
    </>
  );
}

const LEVEL_HINTS: Record<ServerNotifyLevel, string> = {
  all: "A notification for every message in the channels you can see.",
  mentions: "Only when someone mentions you, your role, @everyone or @here.",
  nothing: "No notifications from this server.",
};

/**
 * The connected server's notifications (services/voice/notifications.ts),
 * kept apart from Invid.au's, and the voice mention sound. Channels are set
 * from their context menu.
 */
function Notifications({ prefs, change, server }: SectionProps & { server?: { id: string; name: string } }) {
  const serverId = server?.id;
  const [notify, setNotify] = useState<ServerNotifyPrefs | null>(() => (serverId ? loadServerNotifyPrefs(serverId) : null));
  useEffect(() => {
    if (!serverId) return setNotify(null);
    setNotify(loadServerNotifyPrefs(serverId));
    return onServerNotifyPrefs((id, next) => { if (id === serverId) setNotify(next); });
  }, [serverId]);
  const update = (patch: Partial<Omit<ServerNotifyPrefs, "channels">>) => { if (serverId) updateServerNotifyPrefs(serverId, patch); };

  return (
    <>
      {server && notify ? (
        <>
          <fieldset class="vsettings__group">
            <legend>{server.name}</legend>
            <div class="vmodes" role="radiogroup" aria-label={`Notifications for ${server.name}`}>
              {SERVER_NOTIFY_LEVELS.map((level) => (
                <label class={`vmode${notify.level === level.id ? " is-active" : ""}`} key={level.id}>
                  <input type="radio" name="voice-notify-level" checked={notify.level === level.id} onChange={() => update({ level: level.id })} />
                  <span><strong>{level.label}</strong><small>{LEVEL_HINTS[level.id]}</small></span>
                </label>
              ))}
            </div>
          </fieldset>
          <Switch
            checked={notify.suppressEveryone}
            label="Suppress @everyone and @here"
            hint="They no longer count as mentioning you."
            onChange={(suppressEveryone) => update({ suppressEveryone })}
          />
          <Switch
            checked={notify.suppressRoles}
            label="Suppress role mentions"
            hint="Mentions of your roles no longer count as mentioning you."
            onChange={(suppressRoles) => update({ suppressRoles })}
          />
          <Switch
            checked={notify.muted}
            label="Mute this server"
            hint="No notifications and no unread highlights. Channels can be set apart from their right-click menu."
            onChange={(muted) => update({ muted })}
          />
        </>
      ) : (
        <p class="voice-form__hint">Connect to a server to change its notifications.</p>
      )}
      <p class="voice-form__hint">Voice server notifications are separate from Invid.au's messages. Mute notifications in the tray menu silences both.</p>

      <Switch
        checked={prefs.mentionSound}
        label="Mention sound"
        hint="Played when someone mentions you, whatever the sound pack."
        onChange={(mentionSound) => change({ mentionSound })}
      />
      <div class="field">
        <label for="voice-mention-volume">Mention sound volume</label>
        <div class="vsettings__row">
          <input
            id="voice-mention-volume"
            type="range"
            min={0}
            max={1}
            step={0.05}
            disabled={!prefs.mentionSound}
            value={prefs.mentionVolume}
            onInput={(event) => change({ mentionVolume: Number(event.currentTarget.value) })}
          />
          <button type="button" class="button button--sm" onClick={() => playMentionSound(true)}><Icon name="play_arrow" size={18} />Play</button>
        </div>
      </div>
    </>
  );
}

function Hotkeys({ prefs, change, failed, connected }: SectionProps & { failed: string[]; connected: boolean }) {
  const [capturing, setCapturing] = useState<number | null>(null);
  const set = (hotkeys: Hotkey[]) => change({ hotkeys });
  const update = (index: number, patch: Partial<Hotkey>) => set(prefs.hotkeys.map((hotkey, at) => (at === index ? { ...hotkey, ...patch } : hotkey)));
  const unused = HOTKEY_ACTIONS.find((action) => !prefs.hotkeys.some((hotkey) => hotkey.action === action.id)) ?? HOTKEY_ACTIONS[0];

  return (
    <>
      {prefs.hotkeys.length === 0 && <p class="voice-form__hint">No hotkeys yet. Add one to mute, talk or switch microphone from the keyboard.</p>}
      <ul class="vhotkeys" aria-label="Hotkeys">
        {prefs.hotkeys.map((hotkey, index) => {
          const label = HOTKEY_ACTIONS.find((action) => action.id === hotkey.action)?.label ?? hotkey.action;
          const clash = hotkey.keys && prefs.hotkeys.some((other, at) => at !== index && other.keys === hotkey.keys);
          return (
            <li key={index}>
              <select class="input" aria-label={`Action for hotkey ${index + 1}`} value={hotkey.action} onChange={(event) => update(index, { action: event.currentTarget.value })}>
                {HOTKEY_ACTIONS.map((action) => <option key={action.id} value={action.id}>{action.label}</option>)}
              </select>
              <button
                type="button"
                data-hotkey-capture
                class={`button button--sm vhotkeys__keys${capturing === index ? " is-capturing" : ""}`}
                aria-label={capturing === index ? `Press the keys for ${label}` : `Keys for ${label}: ${keysLabel(hotkey.keys)}`}
                onClick={() => setCapturing(capturing === index ? null : index)}
                onBlur={() => setCapturing((current) => (current === index ? null : current))}
                onKeyDown={(event) => {
                  if (capturing !== index) return;
                  event.preventDefault();
                  event.stopPropagation();
                  if (event.code === "Escape") return setCapturing(null);
                  const keys = keysOf(event);
                  if (!keys) return;
                  update(index, { keys });
                  setCapturing(null);
                }}
              >
                {capturing === index ? "Press keys…" : keysLabel(hotkey.keys)}
              </button>
              <IconButton icon="delete" label={`Remove hotkey for ${label}`} size="md" onClick={() => set(prefs.hotkeys.filter((_, at) => at !== index))} />
              {clash && <small class="vhotkeys__note">These keys are bound twice; both actions will run.</small>}
              {hotkey.keys && failed.includes(hotkey.keys) && <small class="vhotkeys__note">Another app holds these keys, so they only work while Invid Desktop has the focus.</small>}
              {prefs.globalHotkeys && isBareKey(hotkey.keys) && <small class="vhotkeys__note">A single key is taken from other apps while you are connected. Pick a key you don't type with, or add Ctrl, Alt or Shift.</small>}
            </li>
          );
        })}
      </ul>
      <div class="vsettings__row">
        <button type="button" class="button button--sm" onClick={() => set([...prefs.hotkeys, { action: unused.id, keys: "" }])}><Icon name="add" size={18} />Add hotkey</button>
      </div>
      <Switch
        checked={prefs.globalHotkeys}
        label="Work while another app has the focus"
        hint="Hotkeys are active only while you are connected to a server. Mouse buttons cannot be bound."
        onChange={(globalHotkeys) => change({ globalHotkeys })}
      />
      {!connected && <p class="voice-form__hint">Connect to a server to try your hotkeys.</p>}
    </>
  );
}

const AWAY_AFTER = [0, 5, 10, 15, 30, 60];

function Away({ prefs, change }: SectionProps) {
  return (
    <>
      <Switch
        checked={prefs.rememberMute}
        label="Remember mute and deafen"
        hint="Connect muted or deafened if you were when you last left."
        onChange={(rememberMute) => change({ rememberMute })}
      />
      <div class="field">
        <label for="voice-away-after">Go away when idle</label>
        <select id="voice-away-after" class="input input--lg" value={prefs.autoAwayMinutes} onChange={(event) => change({ autoAwayMinutes: Number(event.currentTarget.value) })}>
          {AWAY_AFTER.map((minutes) => <option key={minutes} value={minutes}>{minutes === 0 ? "Never" : `After ${minutes} minutes`}</option>)}
        </select>
        <span class="voice-form__hint">Idle means no keyboard or mouse input and no talking. You come back as soon as you return.</span>
      </div>
      <div class="field">
        <label for="voice-away-message">Away message</label>
        <input id="voice-away-message" class="input input--lg" maxLength={80} placeholder="Shown beside your name, such as Back in 5" value={prefs.awayMessage} onInput={(event) => change({ awayMessage: event.currentTarget.value })} />
      </div>
      <Switch
        checked={prefs.awayMutes}
        label="Mute and deafen while away"
        hint="Your microphone and speakers come back on when you return."
        onChange={(awayMutes) => change({ awayMutes })}
      />
    </>
  );
}
