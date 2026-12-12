// Voice mode's smaller dialogs: a line of text, a channel's settings, one
// person's volume, and a channel's files.

import { useEffect, useRef, useState } from "preact/hooks";
import type { Confirm } from "../../components/confirm";
import { clockTime, dayLabel } from "../../components/time";
import { toastError } from "../../components/toast";
import { Dialog, EmptyState, errorMessage, Icon, IconButton, Spinner } from "../../components/ui";
import { loadVoicePrefs, saveVoicePrefs } from "../../services/voice/bookmarks";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import { timedOut } from "../../services/voice/permissions";
import { UNSHARED_TEXT, type Channel, type ChannelFile, type ChannelKind, type Member } from "../../services/voice/types";
import { WAITING_TEXT } from "./Chat";
import { SLOWMODE_CHOICES, slowmodeLabel } from "./ChannelHeader";
import type { Ask } from "./useVoiceUi";
import { act, formatBytes, iso } from "./util";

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

interface Upload {
  key: number;
  name: string;
  done: number;
  cancel: AbortController;
}

/**
 * A channel's files: upload, download and delete. Files can also be dropped
 * onto it. Uploads still going when it closes are cancelled.
 */
export function FilesDialog({ voice, state, channelId, onConfirm, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  channelId: string;
  onConfirm: (confirm: Confirm) => void;
  onClose: () => void;
}) {
  const channel = state.channels.find((item) => item.id === channelId);
  const [files, setFiles] = useState<ChannelFile[] | null>(null);
  const [error, setError] = useState("");
  const [uploads, setUploadsState] = useState<Upload[]>([]);
  const uploadsRef = useRef<Upload[]>([]);
  const [over, setOver] = useState(false);
  const picker = useRef<HTMLInputElement>(null);
  const nextKey = useRef(1);
  const changed = state.filesChanged[channelId] ?? 0;
  const limit = state.fileLimit;
  const setUploads = (change: (current: Upload[]) => Upload[]) => {
    uploadsRef.current = change(uploadsRef.current);
    setUploadsState(uploadsRef.current);
  };

  useEffect(() => {
    let current = true;
    voice.listFiles(channelId).then(
      (loaded) => { if (current) { setFiles(loaded); setError(""); } },
      (failure) => { if (current) setError(errorMessage(failure)); },
    );
    return () => { current = false; };
  }, [channelId, changed, state.keysTick]);
  // The channel was deleted while its files were open.
  useEffect(() => {
    if (!channel) onClose();
  }, [channel]);
  useEffect(() => () => uploadsRef.current.forEach((upload) => upload.cancel.abort()), []);

  function send(list: FileList | File[] | null | undefined) {
    for (const file of Array.from(list ?? [])) {
      const upload: Upload = { key: nextKey.current++, name: file.name, done: 0, cancel: new AbortController() };
      setUploads((current) => [...current, upload]);
      voice.uploadFile(channelId, file, (done) => {
        setUploads((current) => current.map((item) => (item.key === upload.key ? { ...item, done } : item)));
      }, upload.cancel.signal).catch((failure) => {
        if (!upload.cancel.signal.aborted) toastError(`Couldn't upload ${file.name}`, failure);
      }).finally(() => setUploads((current) => current.filter((item) => item.key !== upload.key)));
    }
  }

  const mayDelete = (file: ChannelFile) => file.uploader.id === state.me?.id || voice.canIn(channelId, "text.manage");
  // Uploading needs text.attach here, and is refused while timed out.
  const mayUpload = limit.enabled && voice.canIn(channelId, "text.attach") && !timedOut(state);

  return (
    <Dialog
      title={`Files in ${channel?.name ?? "channel"}`}
      onClose={onClose}
      footer={(
        <>
          <small class="vfiles__limit">{limit.enabled ? `Up to ${Math.floor(limit.maxBytes / 1048576)} MB a file. Everyone on the server can download them.` : "File transfer is switched off on this server."}</small>
          <button type="button" class="button button--ghost" onClick={onClose}>Close</button>
          <button type="button" class="button button--primary" disabled={!mayUpload} onClick={() => picker.current?.click()}><Icon name="upload" size={18} />Upload</button>
        </>
      )}
    >
      <div
        class={`vfiles${over ? " is-over" : ""}`}
        onDragOver={(event) => {
          if (!mayUpload || !event.dataTransfer?.types.includes("Files")) return;
          event.preventDefault();
          setOver(true);
        }}
        onDragLeave={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setOver(false);
        }}
        onDrop={(event) => {
          setOver(false);
          if (!mayUpload || !event.dataTransfer?.files.length) return;
          event.preventDefault();
          send(event.dataTransfer.files);
        }}
      >
        <input ref={picker} type="file" multiple hidden aria-label="Choose files to upload" onChange={(event) => { send(event.currentTarget.files); event.currentTarget.value = ""; }} />
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
        {!files && !error && <Spinner label="Loading files" />}
        {uploads.map((upload) => (
          <div class="vfile vfile--upload" key={upload.key}>
            <Icon name="upload_file" />
            <span class="vfile__text">
              <strong>{upload.name}</strong>
              <progress max={1} value={upload.done} aria-label={`Uploading ${upload.name}`} />
            </span>
            <small>{Math.round(upload.done * 100)}%</small>
            <IconButton icon="close" label={`Cancel uploading ${upload.name}`} onClick={() => upload.cancel.abort()} />
          </div>
        ))}
        {files?.length === 0 && uploads.length === 0 && (
          <EmptyState icon="folder_open" title="No files here yet" sub={limit.enabled ? "Upload a file, or drop one here, to share it with the server." : "File transfer is switched off on this server."} />
        )}
        {files && files.length > 0 && (
          <ul class="vfiles__list" aria-label="Files">
            {files.map((file) => {
              const opened = file.opened;
              const readable = opened?.status === "ok" || opened?.status === "plain";
              const name = opened?.status === "ok" ? opened.name : opened?.status === "plain" ? file.name
                : opened?.status === "waiting" ? WAITING_TEXT
                  : opened?.status === "failed" && opened.reason === "unshared" ? UNSHARED_TEXT : "This file can't be decrypted";
              const size = file.meta ? Math.max(0, file.size - 16) : file.size;
              return (
                <li class={`vfile${readable ? "" : " is-sealed"}`} key={file.id}>
                  <Icon name={readable ? "description" : "lock"} />
                  <span class="vfile__text">
                    <strong title={name}>{name}</strong>
                    <small>
                      {formatBytes(size)} · {file.uploader.username} · {dayLabel(iso(file.createdAt))} {clockTime(iso(file.createdAt))}
                      {opened?.status === "plain" && <span class="line__flag">Not encrypted</span>}
                      {opened?.status === "ok" && !opened.verified && <span class="line__flag is-warning"><Icon name="warning" size={14} />Uploader couldn't be verified</span>}
                    </small>
                  </span>
                  {readable && (
                    <IconButton icon="download" label={`Download ${name}`} size="md" onClick={() => act(`Couldn't download ${name}`, voice.saveFile(file))} />
                  )}
                  {mayDelete(file) && (
                    <IconButton
                      icon="delete"
                      label={`Delete ${readable ? name : "this file"}`}
                      size="md"
                      onClick={() => onConfirm({ title: "Delete file", body: `Delete ${readable ? name : "this file"} for everyone on the server?`, label: "Delete", run: () => voice.deleteFile(file.id) })}
                    />
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </Dialog>
  );
}
