// The voice tabs of Settings (src/app/Settings.tsx), in the sections
// TeamSpeak's options have: Voice audio (the microphone, when it transmits,
// and the speakers), Voice sounds (the sound pack and the mention sound),
// Hotkeys, Away, and the connected server's Notifications and Security.
// Changes are saved as they are made and apply at once, in a channel or out
// of one, and work whether or not a server is connected.

import { useEffect, useRef, useState } from "preact/hooks";
import { onLinux } from "../../app/platform";
import type { Confirm } from "../../components/confirm";
import { toast, toastError } from "../../components/toast";
import { Icon, IconButton, Range, Switch } from "../../components/ui";
import { bookmarkSync, loadVoicePrefs, saveVoicePrefs, setBookmarkSync, type Hotkey, type TransmitMode, type VoicePrefs } from "../../services/voice/bookmarks";
import { serverLabel, type VoiceClient, type VoiceState } from "../../services/voice/client";
import { resetConfirmText } from "../../services/voice/deviceReset";
import { Hotkeys as TestKeys, HOTKEY_ACTIONS, isBareKey, keysLabel, keysOf } from "../../services/voice/hotkeys";
import { voiceDevices, type VoiceDevice } from "../../services/voice/audioDevices";
import { captureKey, Gate, micReason } from "../../services/voice/gate";
import { onVoicePrefs } from "../../services/voice/prefs";
import { decibels } from "../../services/voice/levels";
import {
  loadServerNotifyPrefs, onServerNotifyPrefs, SERVER_NOTIFY_LEVELS, updateServerNotifyPrefs, type ServerNotifyLevel, type ServerNotifyPrefs,
} from "../../services/voice/notifications";
import { BUILT_IN_PACKS, QUIET_BY_DEFAULT, customPacks, importPack, playMentionSound, playSound, removePack, SOUND_EVENTS, soundOff, type CustomPack } from "../../services/voice/sounds";
import { OwnDevices, SecurityCode } from "./ClientInfo";
import { copyDiagnostics } from "./copyDiagnostics";
import { DeveloperStats } from "./DeveloperStats";

/** The quietest and loudest levels the meter and the sensitivity slider span, in dBFS. */
const METER_MIN = -70;
const METER_MAX = 0;
const meterPercent = (db: number) => Math.min(100, Math.max(0, ((db - METER_MIN) / (METER_MAX - METER_MIN)) * 100));

interface VoicePrefsProps {
  prefs: VoicePrefs;
  change: (patch: Partial<VoicePrefs>) => void;
}

/** Voice settings as stored, and a way to change some of them. */
export function useVoicePrefs(): VoicePrefsProps {
  const [prefs, setPrefs] = useState<VoicePrefs>(loadVoicePrefs);
  const change = (patch: Partial<VoicePrefs>) => {
    // Read again first: a hotkey may have changed a setting while this is open.
    const next = { ...loadVoicePrefs(), ...patch };
    setPrefs(next);
    saveVoicePrefs(next);
  };
  return { prefs, change };
}

function useDevices(): VoiceDevice[] {
  const [devices, setDevices] = useState<VoiceDevice[]>([]);
  useEffect(() => {
    const load = () => void voiceDevices().then(setDevices, () => undefined);
    load();
    navigator.mediaDevices?.addEventListener("devicechange", load);
    return () => navigator.mediaDevices?.removeEventListener("devicechange", load);
  }, []);
  return devices;
}

const deviceOptions = (devices: VoiceDevice[], kind: MediaDeviceKind, fallback: string) => devices
  .filter((device) => device.kind === kind && device.deviceId && device.deviceId !== "default" && device.deviceId !== "communications")
  .map((device, index) => <option key={device.deviceId} value={device.deviceId}>{device.label || `${fallback} ${index + 1}`}</option>);

/**
 * The microphone, opened here for the test: its level for the meter, and
 * the person's own voice played back to them as the channel would hear it.
 */
function useMicTest(prefs: VoicePrefs, voice: VoiceClient) {
  const [testing, setTesting] = useState(false);
  const [level, setLevel] = useState(METER_MIN);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  const gate = useRef<Gate | undefined>(undefined);
  const connected = voice.state.phase === "connected";
  const keys = JSON.stringify(prefs.hotkeys);
  const capture = captureKey(prefs);

  useEffect(() => {
    if (!testing) return;
    let stopped = false;
    setError("");
    const failed = (reason: unknown) => {
      if (stopped) return;
      setError(micReason(reason));
      setTesting(false);
    };
    const test = new Gate({
      activity: (_, open, level) => {
        setOpen(open);
        setLevel(Math.max(METER_MIN, decibels(level)));
      },
      failed,
      retryWithBrowser: () => setRetry((value) => value + 1),
    });
    gate.current = test;
    voice.testMicrophone(test);
    void test.start(prefs).then(() => {
      if (!stopped) voice.testMicrophone(test);
    }).catch(failed);
    return () => {
      stopped = true;
      gate.current = undefined;
      test.stop();
      setLevel(METER_MIN);
      setOpen(false);
    };
  }, [testing, capture, prefs.outputId, retry, voice]);

  useEffect(() => {
    if (testing) return () => voice.testMicrophone();
  }, [testing, voice]);

  // When disconnected there are no session hotkeys. Listen in this window
  // only so the same hold actions can be tried before joining a server.
  useEffect(() => {
    if (!testing || connected) return;
    let held = false;
    let muted = false;
    const update = () => gate.current?.configure(loadVoicePrefs(), held, !muted);
    const hotkeys = new TestKeys((action, down) => {
      if (action === "ptt") held = down;
      if (action === "push_mute") muted = down;
      update();
    });
    void hotkeys.bind(prefs.hotkeys.filter(({ action }) => action === "ptt" || action === "push_mute"), false);
    const stop = onVoicePrefs(update);
    return () => {
      stop();
      hotkeys.stop();
    };
  }, [testing, connected, keys]);

  return { testing, setTesting, level, open, error };
}

const percentLabel = (value: number) => `${Math.round(value * 100)}%`;

const TRANSMIT_MODES: { id: TransmitMode; label: string; hint: string }[] = [
  { id: "voice", label: "Voice activation", hint: "Transmits when you speak above the level below." },
  { id: "ptt", label: "Push to talk", hint: "Transmits only while you hold a key." },
  { id: "continuous", label: "Continuous", hint: "Always transmits while you are unmuted." },
];

/** The microphone, when it transmits, a test, and the speakers. */
export function VoiceAudio({ prefs, change, onHotkeys, voice }: VoicePrefsProps & { voice: VoiceClient; onHotkeys: () => void }) {
  const devices = useDevices();
  const test = useMicTest(prefs, voice);
  const talkKey = prefs.hotkeys.find((hotkey) => hotkey.action === "ptt" && hotkey.keys);
  return (
    <>
      <fieldset class="vsettings__group">
        <legend>Microphone</legend>
        <div class="field">
          <label for="voice-input">Microphone</label>
          <select id="voice-input" class="input input--lg" value={prefs.inputId} onChange={(event) => change({ inputId: event.currentTarget.value })}>
            <option value="">System default</option>
            {deviceOptions(devices, "audioinput", "Microphone")}
          </select>
        </div>
      </fieldset>

      <fieldset class="vsettings__group">
        <legend>Transmit</legend>
        <div class="vmodes" role="radiogroup" aria-label="When the microphone transmits">
          {TRANSMIT_MODES.map((mode) => (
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
              <Range
                id="voice-sensitivity"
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

        {prefs.transmit === "voice" && (
          <div class="field">
            <label for="voice-activation-release">Voice activation release delay: {prefs.voiceReleaseMs} ms</label>
            <Range id="voice-activation-release" min={50} max={1500} step={10} value={prefs.voiceReleaseMs} onInput={(event) => change({ voiceReleaseMs: Number(event.currentTarget.value) })} />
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
              <Range id="voice-release" min={0} max={1000} step={50} value={prefs.pttReleaseMs} onInput={(event) => change({ pttReleaseMs: Number(event.currentTarget.value) })} />
            </div>
          </>
        )}
      </fieldset>

      <fieldset class="vsettings__group">
        <legend>Test</legend>
        <div class="vsettings__row">
          <span class="vsettings__lamp" data-on={test.open}>
            {test.testing ? (test.open ? "Transmitting: you should hear yourself" : "Not transmitting") : "The test pauses your microphone in the channel. Use headphones to avoid echo."}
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
        {prefs.transmit === "voice" && (
          <Switch checked={prefs.autoSensitivity} label="Automatic sensitivity" hint="Raise the activation level above steady background noise. The slider sets the lowest level." onChange={(autoSensitivity) => change({ autoSensitivity })} />
        )}
        <Switch checked={prefs.autoGainControl} label="Automatic gain" hint="Evens out your volume as you move closer to or further from the microphone." onChange={(autoGainControl) => change({ autoGainControl })} />
      </fieldset>

      <fieldset class="vsettings__group">
        <legend>Playback</legend>
        <div class="field">
          <label for="voice-output">Speakers</label>
          <select id="voice-output" class="input input--lg" value={prefs.outputId} onChange={(event) => change({ outputId: event.currentTarget.value })}>
            <option value="">System default</option>
            {deviceOptions(devices, "audiooutput", "Speakers")}
          </select>
        </div>
        <div class="field">
          <label for="voice-volume">Voice volume: {percentLabel(prefs.outputVolume)}</label>
          <Range id="voice-volume" min={0} max={1} step={0.05} value={prefs.outputVolume} onInput={(event) => change({ outputVolume: Number(event.currentTarget.value) })} />
          <small class="voice-form__hint">Everyone in the channel and their screen shares. Right-click a person to turn only them down.</small>
        </div>
        <div class="field">
          <label for="voice-sound-volume">Sound pack volume: {percentLabel(prefs.soundVolume)}</label>
          <Range id="voice-sound-volume" min={0} max={1} step={0.05} value={prefs.soundVolume} onInput={(event) => change({ soundVolume: Number(event.currentTarget.value) })} />
        </div>
        <div class="vsettings__row">
          <span>Check that the speakers above are the ones you hear.</span>
          <button type="button" class="button button--sm" onClick={() => playSound("connected", true)}><Icon name="volume_up" size={18} />Play test sound</button>
        </div>
      </fieldset>
      <fieldset class="vsettings__group">
        <legend>Troubleshooting</legend>
        <div class="vsettings__row">
          <span>Copy a report of the app, the connection, your audio devices and recent errors, to paste into a bug report. It leaves out messages, people's names, keys and file names.</span>
          <button
            type="button"
            class="button button--sm"
            onClick={() => void copyDiagnostics(voice).then(
              (copied) => toast(copied ? "Diagnostics copied" : "Couldn't copy diagnostics", copied ? "Paste them into your bug report." : "", !copied),
              (failure) => toastError("Couldn't copy diagnostics", failure),
            )}
          ><Icon name="content_copy" size={18} />Copy diagnostics</button>
        </div>
        <Switch
          checked={prefs.developerStats}
          label="Developer statistics"
          hint="Timing and connection figures from the voice engine, shown here while you're in voice and added to Copy diagnostics. They stay on this computer."
          onChange={(developerStats) => change({ developerStats })}
        />
        {prefs.developerStats && <DeveloperStats voice={voice} />}
      </fieldset>
    </>
  );
}

/** The sound pack and which events play one, and the mention sound. */
export function VoiceSounds({ prefs, change }: VoicePrefsProps) {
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
      <fieldset class="vsettings__group">
        <legend>Sound pack</legend>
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
              <Icon name="folder_open" size={18} />Add a pack…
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
      </fieldset>

      <fieldset class="vsettings__group">
        <legend>Events</legend>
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
      </fieldset>

      <fieldset class="vsettings__group">
        <legend>Mention sound</legend>
        <Switch
          checked={prefs.mentionSound}
          label="Mention sound"
          hint="Played when someone mentions you, whatever the sound pack."
          onChange={(mentionSound) => change({ mentionSound })}
        />
        <div class="field">
          <label for="voice-mention-volume">Mention sound volume</label>
          <div class="vsettings__row">
            <Range
              id="voice-mention-volume"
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
      </fieldset>
    </>
  );
}

export function Hotkeys({
  prefs,
  change,
  failed,
  note = null,
  triggers = {},
  connected,
}: VoicePrefsProps & { failed: string[]; note?: string | null; triggers?: Record<string, string>; connected: boolean }) {
  const [capturing, setCapturing] = useState<number | null>(null);
  const set = (hotkeys: Hotkey[]) => change({ hotkeys });
  const update = (index: number, patch: Partial<Hotkey>) => set(prefs.hotkeys.map((hotkey, at) => (at === index ? { ...hotkey, ...patch } : hotkey)));
  const unused = HOTKEY_ACTIONS.find((action) => !prefs.hotkeys.some((hotkey) => hotkey.action === action.id)) ?? HOTKEY_ACTIONS[0];

  return (
    <>
      <fieldset class="vsettings__group">
        <legend>Hotkeys</legend>
        {prefs.hotkeys.length === 0 && <p class="voice-form__hint">No hotkeys yet. Add one to mute, talk or switch microphone from the keyboard.</p>}
        {note && prefs.globalHotkeys && <p class="voice-form__hint">{note}</p>}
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
                {hotkey.keys && failed.includes(hotkey.keys) && <small class="vhotkeys__note">{onLinux ? "Your desktop didn't take these keys" : "Another app holds these keys"}, so they only work while Invid Desktop has the focus.</small>}
                {hotkey.keys && triggers[hotkey.keys] && <small class="vhotkeys__note">Your desktop triggers this with {triggers[hotkey.keys]}. Change it in your desktop's keyboard settings.</small>}
                {prefs.globalHotkeys && isBareKey(hotkey.keys) && <small class="vhotkeys__note">A single key is taken from other apps while you are connected. Pick a key you don't type with, or add Ctrl, Alt or Shift.</small>}
              </li>
            );
          })}
        </ul>
        <div class="vsettings__row">
          <button type="button" class="button button--sm" onClick={() => set([...prefs.hotkeys, { action: unused.id, keys: "" }])}><Icon name="add" size={18} />Add hotkey</button>
        </div>
      </fieldset>
      <fieldset class="vsettings__group">
        <legend>While in another app</legend>
        <Switch
          checked={prefs.globalHotkeys}
          label="Work while another app has the focus"
          hint="Hotkeys are active only while you are connected to a server. Mouse buttons cannot be bound."
          onChange={(globalHotkeys) => change({ globalHotkeys })}
        />
        {!connected && <p class="voice-form__hint">Connect to a server to try your hotkeys.</p>}
      </fieldset>
    </>
  );
}

const AWAY_AFTER = [0, 5, 10, 15, 30, 60];

/** Whether this account's saved servers are kept on Invid.au for its other devices. */
function SyncServers() {
  const [on, setOn] = useState(() => bookmarkSync() === true);
  return (
    <Switch
      checked={on}
      label="Sync saved servers with my Invid account"
      hint="Stores their names and addresses on Invid.au so your other devices show them. Passwords and trusted certificates stay on this computer."
      onChange={(next) => { setBookmarkSync(next); setOn(next); }}
    />
  );
}

export function Away({ prefs, change }: VoicePrefsProps) {
  return (
    <fieldset class="vsettings__group">
      <legend>Away</legend>
      <SyncServers />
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
    </fieldset>
  );
}

const LEVEL_HINTS: Record<ServerNotifyLevel, string> = {
  all: "A notification for every message in the channels you can see.",
  mentions: "Only when someone mentions you, your role, @everyone or @here.",
  nothing: "No notifications from this server.",
};

/**
 * The connected server's notifications (services/voice/notifications.ts),
 * kept apart from Invid.au's. Channels are set from their context menu.
 */
export function VoiceNotifications({ server }: { server?: { id: string; name: string } }) {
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
        </fieldset>
      ) : (
        <p class="voice-form__hint">Connect to a server to change its notifications.</p>
      )}
      <p class="voice-form__hint">Voice server notifications are separate from Invid.au's messages. Mute all notifications (Messages tab, or the tray menu) silences both.</p>
    </>
  );
}

/**
 * Linux only: screen share video uses Cisco's OpenH264, which the app
 * downloads from Cisco (src-tauri/src/video_codec.rs). Cisco's terms for
 * that binary ask apps to credit it like this.
 */
function CodecNotice() {
  if (!onLinux) return null;
  return (
    <p class="voice-form__hint">
      Screen shares use the OpenH264 Video Codec provided by Cisco Systems, Inc. Invid Desktop downloads it from Cisco the first time you
      watch or share a screen, and checks it before use.
    </p>
  );
}

/** Your own security code and devices on the connected server, as your Client info shows them. */
export function Security({ voice, state, onConfirm }: { voice: VoiceClient; state: VoiceState; onConfirm: (confirm: Confirm) => void }) {
  const me = state.phase === "connected" ? state.me : undefined;
  if (!me) {
    return (
      <>
        <p class="voice-form__hint">Connect to a server to see your security code and devices there.</p>
        <CodecNotice />
      </>
    );
  }
  return (
    <>
      <SecurityCode voice={voice} state={state} member={me} />
      {state.server && <p class="voice-form__hint">Encryption keys are per server: this is {state.server.name}.</p>}
      <OwnDevices voice={voice} state={state} onConfirm={onConfirm} />
      {state.address && (
        <div class="vcode">
          <h3 class="vcode__title"><Icon name="key" size={16} />Reset keys for this server</h3>
          <p class="voice-form__hint">If this computer's keys for {serverLabel(state)} stop working (after {onLinux ? "a keyring reset" : "a Windows profile change"} or a reinstall), give it a new device here. You are reconnected.</p>
          <button
            type="button"
            class="button button--sm"
            onClick={() => {
              const address = state.address!;
              onConfirm({ ...resetConfirmText(serverLabel(state)), run: () => voice.resetDeviceKeys({ ...address, name: state.server?.name ?? "" }) });
            }}
          >Reset keys for this server</button>
        </div>
      )}
      <CodecNotice />
    </>
  );
}
