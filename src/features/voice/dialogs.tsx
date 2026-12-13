// Voice mode's smaller dialogs: a line of text, a channel's or category's
// settings and one person's volume.

import { useState } from "preact/hooks";
import { Dialog, errorMessage, Icon } from "../../components/ui";
import { loadVoicePrefs, saveVoicePrefs } from "../../services/voice/bookmarks";
import { categoryOf } from "../../services/voice/channelList";
import { serverLabel, type VoiceClient, type VoiceState } from "../../services/voice/client";
import { hasFeature } from "../../services/voice/state";
import { CATEGORY_ICONS, DESCRIPTION_MAX, USER_LIMIT_MAX, type Category, type Channel, type ChannelKind, type Member } from "../../services/voice/types";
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

/** What the dialog makes or edits: a channel of a kind, or a category. */
type DialogKind = ChannelKind | "category";

/** The words each category icon is read out as (the server takes these icons only). */
const CATEGORY_ICON_LABELS: Record<(typeof CATEGORY_ICONS)[number], string> = {
  folder: "Folder", sports_esports: "Games", emoji_events: "Trophy", campaign: "Announcements",
  groups: "People", shield: "Shield", school: "Coaching", videocam: "Video",
  mic: "Mic", star: "Star", bolt: "Bolt", local_fire_department: "Fire",
  military_tech: "Medal", calendar_month: "Calendar", coffee: "Off-topic", lock: "Private",
};

/** A category's icon as the sidebar draws it: one it doesn't know shows as a folder. */
export const categoryIcon = (icon: string) => (icon in CATEGORY_ICON_LABELS ? icon : "folder");

/**
 * Edits `channel` or `category`, or creates a channel or category starting as
 * `kind` (in `categoryId`, for a channel). A channel's kind is chosen once, here.
 */
export function ChannelDialog({ voice, state, channel, category, kind: initialKind = "voice", categoryId = null, onClose, onCreated }: {
  voice: VoiceClient;
  state: VoiceState;
  channel?: Channel;
  category?: Category;
  kind?: DialogKind;
  categoryId?: string | null;
  onClose: () => void;
  onCreated?: (channel: Channel) => void;
}) {
  const categories = hasFeature(state, "categories") ? [...state.categories].sort((a, b) => a.position - b.position) : [];
  const [form, setForm] = useState({
    name: channel?.name ?? category?.name ?? "",
    kind: channel?.kind ?? (category ? "category" : initialKind) as DialogKind,
    icon: categoryIcon(category?.icon ?? "folder"),
    categoryId: channel ? categoryOf(channel, categories) ?? "" : categoryId ?? "",
    topic: channel?.topic ?? "",
    description: channel?.description ?? "",
    kbps: (channel?.bitrate ?? 64_000) / 1000,
    userLimit: channel?.userLimit ? String(channel.userLimit) : "",
    screenshare: channel?.screenshare ?? true,
    slowmode: channel?.slowmode ?? 0,
  });
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const editing = Boolean(channel || category);
  const isCategory = form.kind === "category";
  const voiced = form.kind === "voice";
  const limit = Math.min(USER_LIMIT_MAX, Math.max(0, Math.floor(Number(form.userLimit) || 0)));
  async function save() {
    setBusy(true);
    setError("");
    try {
      if (category) {
        const change = {
          ...(form.name !== category.name ? { name: form.name } : {}),
          ...(form.icon !== category.icon ? { icon: form.icon } : {}),
        };
        if (Object.keys(change).length) await voice.updateCategory(category.id, change);
      } else if (isCategory) {
        await voice.createCategory({ name: form.name, icon: form.icon });
      } else if (channel) {
        // Only what changed is sent, so a field this server lacks is never touched.
        const next = {
          name: form.name, topic: form.topic, slowmode: form.slowmode,
          ...(categories.length ? { categoryId: form.categoryId || null } : {}),
          ...(hasFeature(state, "channel.description") ? { description: form.description } : {}),
          // Bitrate, screen sharing and a limit mean nothing without voice.
          ...(voiced ? { bitrate: form.kbps * 1000, screenshare: form.screenshare } : {}),
          ...(voiced && hasFeature(state, "channel.limit") ? { userLimit: limit } : {}),
        };
        const was: Record<string, unknown> = { ...channel, categoryId: categoryOf(channel, categories), description: channel.description ?? "", userLimit: channel.userLimit ?? 0, slowmode: channel.slowmode ?? 0 };
        const change = Object.fromEntries(Object.entries(next).filter(([key, value]) => value !== was[key]));
        if (Object.keys(change).length) await voice.updateChannel(channel.id, change);
      } else {
        const created = await voice.createChannel({
          name: form.name, kind: form.kind as ChannelKind, topic: form.topic, slowmode: form.slowmode,
          ...(form.categoryId ? { categoryId: form.categoryId } : {}),
          ...(voiced ? { bitrate: form.kbps * 1000, screenshare: form.screenshare } : {}),
        });
        onCreated?.(created.channel);
      }
      onClose();
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy(false);
    }
  }
  const kinds: { id: DialogKind; icon: string; label: string; hint: string }[] = [
    { id: "text", icon: "tag", label: "Text", hint: "Messages, images, files and reactions" },
    { id: "voice", icon: "volume_up", label: "Voice", hint: "Talk and share screens, with a chat beside it" },
    ...(hasFeature(state, "categories")
      ? [{ id: "category" as const, icon: "create_new_folder", label: "Category", hint: "Groups channels under a heading with its own icon" }]
      : []),
  ];
  const title = category ? "Edit category"
    : channel ? `Edit ${voiced ? "voice" : "text"} channel`
      : isCategory ? "Create category" : "Create channel";
  return (
    <Dialog
      title={title}
      onClose={onClose}
      footer={(
        <>
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="submit" form="voice-channel" class="button button--primary" disabled={busy}>{editing ? "Save" : "Create"}</button>
        </>
      )}
    >
      <form id="voice-channel" class="voice-form vchannel-form" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        {!editing && (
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
          <label for="voice-channel-name">{isCategory ? "Category name" : "Channel name"}</label>
          {/* Enter here submits the form, which creates or saves. */}
          <div class="vname">
            <Icon name={isCategory ? form.icon : voiced ? "volume_up" : "tag"} size={20} />
            <input id="voice-channel-name" data-autofocus required maxLength={40} autoComplete="off" value={form.name} onInput={(event) => setForm({ ...form, name: event.currentTarget.value })} />
          </div>
        </div>
        {isCategory ? (
          <div class="field">
            <span id="voice-category-icon" class="vchannel-form__label">Icon</span>
            <div class="vicons" role="radiogroup" aria-labelledby="voice-category-icon">
              {CATEGORY_ICONS.map((icon) => (
                <label class={`vicon${form.icon === icon ? " is-active" : ""}`} key={icon} title={CATEGORY_ICON_LABELS[icon]}>
                  <input type="radio" class="visually-hidden" name="voice-category-icon" aria-label={CATEGORY_ICON_LABELS[icon]} checked={form.icon === icon} onChange={() => setForm({ ...form, icon })} />
                  <Icon name={icon} size={22} />
                </label>
              ))}
            </div>
            <small>Everyone on {serverLabel(state)} sees this category. Add channels to it with its + button.</small>
          </div>
        ) : (
          <>
            {categories.length > 0 && (
              <div class="field">
                <label for="voice-channel-category">Category</label>
                <select id="voice-channel-category" class="input input--lg" value={form.categoryId} onChange={(event) => setForm({ ...form, categoryId: event.currentTarget.value })}>
                  <option value="">No category</option>
                  {categories.map((item) => <option key={item.id} value={item.id}>{item.name}</option>)}
                </select>
              </div>
            )}
            <div class="field">
              <label for="voice-channel-topic">Topic</label>
              <input id="voice-channel-topic" class="input input--lg" maxLength={200} value={form.topic} onInput={(event) => setForm({ ...form, topic: event.currentTarget.value })} />
            </div>
            {channel && hasFeature(state, "channel.description") && (
              <div class="field">
                <label for="voice-channel-description">Description</label>
                <textarea id="voice-channel-description" class="input vchannel-form__description" rows={5} maxLength={DESCRIPTION_MAX} value={form.description} onInput={(event) => setForm({ ...form, description: event.currentTarget.value })} />
                <small>Shown in Channel info, where links open in your browser and image links show as pictures.</small>
              </div>
            )}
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
                {channel && hasFeature(state, "channel.limit") && (
                  <div class="field">
                    <label for="voice-channel-limit">User limit</label>
                    <input id="voice-channel-limit" class="input input--lg vchannel-form__limit" type="number" min={0} max={USER_LIMIT_MAX} step={1} inputMode="numeric" placeholder="No limit" value={form.userLimit} onInput={(event) => setForm({ ...form, userLimit: event.currentTarget.value })} />
                    <small>Up to {USER_LIMIT_MAX} people. 0 or empty is no limit. People who manage channels, and anyone moved in, can still join a full channel.</small>
                  </div>
                )}
                <label class="switch">
                  <input type="checkbox" role="switch" checked={form.screenshare} onChange={(event) => setForm({ ...form, screenshare: event.currentTarget.checked })} />
                  <span class="switch__track" />
                  <span class="switch__text"><span>Screen sharing</span><small>Up to 1080p at 30 frames a second</small></span>
                </label>
              </>
            )}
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
