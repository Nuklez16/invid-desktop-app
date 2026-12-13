// Voice mode's smaller dialogs: a line of text, a channel's settings and one
// person's volume.

import { useState } from "preact/hooks";
import { Dialog, errorMessage, Icon } from "../../components/ui";
import { loadVoicePrefs, saveVoicePrefs } from "../../services/voice/bookmarks";
import type { VoiceClient } from "../../services/voice/client";
import type { Channel, ChannelKind, Member } from "../../services/voice/types";
import { SLOWMODE_CHOICES, slowmodeLabel } from "./ChannelHeader";
import type { Ask } from "./useVoiceUi";

/** Asks for one line of text: a privilege key, an away message, a reason. */
export function TextDialog({ ask, onClose }: { ask: Extract<Ask, { kind: "text" }>; onClose: () => void }) {
  const [value, setValue] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  async function run() {
    const clean = value.trim();
    if (!clean && !ask.optional) return;
    setBusy(true);
    setError("");
    try {
      await ask.run(clean);
      onClose();
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy(false);
    }
  }
  return (
    <Dialog
      title={ask.title}
      onClose={onClose}
      footer={(
        <>
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="submit" form="voice-ask" class="button button--primary" disabled={busy}>{ask.action}</button>
        </>
      )}
    >
      <form id="voice-ask" class="voice-form" onSubmit={(event) => { event.preventDefault(); void run(); }}>
        <div class="field">
          <label for="voice-ask-value">{ask.label}</label>
          <input id="voice-ask-value" class="input input--lg" autoComplete="off" maxLength={ask.maxLength} required={!ask.optional} value={value} onInput={(event) => setValue(event.currentTarget.value)} />
        </div>
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </form>
    </Dialog>
  );
}

/** Edits `channel`, or creates a channel starting as `kind`. A channel's kind is chosen once, here. */
export function ChannelDialog({ voice, channel, kind: initialKind = "voice", onClose, onCreated }: {
  voice: VoiceClient;
  channel?: Channel;
  kind?: ChannelKind;
  onClose: () => void;
  onCreated?: (channel: Channel) => void;
}) {
  const [form, setForm] = useState({
    name: channel?.name ?? "",
    kind: channel?.kind ?? initialKind,
    topic: channel?.topic ?? "",
    kbps: (channel?.bitrate ?? 64_000) / 1000,
    screenshare: channel?.screenshare ?? true,
    slowmode: channel?.slowmode ?? 0,
  });
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const voiced = form.kind === "voice";
  async function save() {
    setBusy(true);
    setError("");
    // Bitrate and screen sharing mean nothing without voice, so a text channel leaves them alone.
    const audio = voiced ? { bitrate: form.kbps * 1000, screenshare: form.screenshare } : {};
    try {
      if (channel) {
        await voice.updateChannel(channel.id, { name: form.name, topic: form.topic, slowmode: form.slowmode, ...audio });
      } else {
        const created = await voice.createChannel({ name: form.name, kind: form.kind, topic: form.topic, slowmode: form.slowmode, ...audio });
        onCreated?.(created.channel);
      }
      onClose();
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy(false);
    }
  }
  const kinds: { id: ChannelKind; icon: string; label: string; hint: string }[] = [
    { id: "text", icon: "tag", label: "Text", hint: "Messages, images, files and reactions" },
    { id: "voice", icon: "volume_up", label: "Voice", hint: "Talk and share screens, with a chat beside it" },
  ];
  return (
    <Dialog
      title={channel ? `Edit ${voiced ? "voice" : "text"} channel` : "Create channel"}
      onClose={onClose}
      footer={(
        <>
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="submit" form="voice-channel" class="button button--primary" disabled={busy}>{channel ? "Save" : "Create"}</button>
        </>
      )}
    >
      <form id="voice-channel" class="voice-form" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        {!channel && (
          <fieldset class="vsettings__group">
            <legend>Channel type</legend>
            <div class="vmodes" role="radiogroup" aria-label="Channel type">
              {kinds.map((option) => (
                <label class={`vmode vkind${form.kind === option.id ? " is-active" : ""}`} key={option.id}>
                  <input type="radio" name="voice-channel-kind" checked={form.kind === option.id} onChange={() => setForm({ ...form, kind: option.id })} />
                  <Icon name={option.icon} size={20} />
                  <span><strong>{option.label}</strong><small>{option.hint}</small></span>
                </label>
              ))}
            </div>
          </fieldset>
        )}
        <div class="field">
          <label for="voice-channel-name">Channel name</label>
          <input id="voice-channel-name" class="input input--lg" data-autofocus required maxLength={40} value={form.name} onInput={(event) => setForm({ ...form, name: event.currentTarget.value })} />
        </div>
        <div class="field">
          <label for="voice-channel-topic">Topic</label>
          <input id="voice-channel-topic" class="input input--lg" maxLength={200} value={form.topic} onInput={(event) => setForm({ ...form, topic: event.currentTarget.value })} />
        </div>
        <div class="field">
          <label for="voice-channel-slowmode">Slow mode</label>
          <select id="voice-channel-slowmode" class="input input--lg" value={String(form.slowmode)} onChange={(event) => setForm({ ...form, slowmode: Number(event.currentTarget.value) })}>
            {(SLOWMODE_CHOICES.some((choice) => choice.seconds === form.slowmode) ? SLOWMODE_CHOICES : [...SLOWMODE_CHOICES, { seconds: form.slowmode, label: slowmodeLabel(form.slowmode) }])
              .map((choice) => <option key={choice.seconds} value={String(choice.seconds)}>{choice.label}</option>)}
          </select>
          <small>How long each person waits between messages. People allowed to ignore slow mode aren't limited.</small>
        </div>
        {voiced && (
          <>
            <div class="field">
              <label for="voice-channel-quality">Voice quality: {form.kbps} kbps</label>
              <input id="voice-channel-quality" type="range" min={16} max={128} step={8} value={form.kbps} onInput={(event) => setForm({ ...form, kbps: Number(event.currentTarget.value) })} />
              <small>Opus. 64 kbps suits speech; higher uses more bandwidth for everyone in the channel. Applies straight away to the people inside.</small>
            </div>
            <label class="switch">
              <input type="checkbox" role="switch" checked={form.screenshare} onChange={(event) => setForm({ ...form, screenshare: event.currentTarget.checked })} />
              <span class="switch__track" />
              <span class="switch__text"><span>Screen sharing</span><small>Up to 1080p at 30 frames a second</small></span>
            </label>
          </>
        )}
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </form>
    </Dialog>
  );
}

/** How loud one person is for this person, and nobody else. */
export function VolumeDialog({ member, onClose }: { member: Member; onClose: () => void }) {
  const [volume, setVolume] = useState(() => loadVoicePrefs().userVolume[String(member.id)] ?? 1);
  const change = (value: number) => {
    setVolume(value);
    const prefs = loadVoicePrefs();
    saveVoicePrefs({ ...prefs, userVolume: { ...prefs.userVolume, [String(member.id)]: value } });
  };
  return (
    <Dialog title={`Volume: ${member.username}`} onClose={onClose} footer={<button type="button" class="button button--primary" onClick={onClose}>Done</button>}>
      <div class="voice-form">
        <div class="field">
          <label for="voice-user-volume">{member.username}'s volume: {Math.round(volume * 100)}%</label>
          <input id="voice-user-volume" type="range" min={0} max={1} step={0.05} value={volume} onInput={(event) => change(Number(event.currentTarget.value))} />
          <small class="voice-form__hint">Only changes how loud they are for you.</small>
        </div>
      </div>
    </Dialog>
  );
}
