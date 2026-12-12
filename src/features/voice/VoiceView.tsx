import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { openSite, profilePath } from "../../app/native";
import { ConfirmDialog, type Confirm } from "../../components/confirm";
import { copyText, editEntries, openMenu, type MenuEntry } from "../../components/contextMenu";
import { clockTime, dayLabel, sameDay } from "../../components/time";
import { toast, toastError } from "../../components/toast";
import { Avatar, Dialog, EmptyState, errorMessage, Icon, IconButton, Spinner } from "../../components/ui";
import { loadVoicePrefs, saveVoicePrefs, type VoicePrefs } from "../../services/voice/bookmarks";
import { serverLabel, useVoice, type VoiceClient, type VoiceState } from "../../services/voice/client";
import type { ScreenShare } from "../../services/voice/media";
import type { Channel, Member, TextMessage } from "../../services/voice/types";

const iso = (at: number) => new Date(at).toISOString();
const act = (title: string, work: Promise<unknown>) => void work.catch((failure) => toastError(title, failure));

/** A glyph with a line through it: the icon subset has no "off" microphone. */
export function OffIcon({ name, size }: { name: string; size?: number }) {
  return <span class="icon-off"><Icon name={name} size={size} /></span>;
}

type Ask =
  | { kind: "text"; title: string; label: string; action: string; optional?: boolean; maxLength: number; run: (value: string) => Promise<unknown> }
  | { kind: "channel"; channel: Channel }
  | { kind: "settings" };

/** A voice server: channels and the people in them, and the selected channel's text. */
export function VoiceView({ voice }: { voice: VoiceClient }) {
  const state = useVoice(voice);
  const [selected, setSelected] = useState<string | null>(null);
  const [ask, setAsk] = useState<Ask | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);

  // Follow the person into the channel they join; otherwise keep the choice.
  useEffect(() => {
    if (state.channelId) setSelected(state.channelId);
  }, [state.channelId]);
  const shown = state.channels.find((channel) => channel.id === selected)
    ?? state.channels.find((channel) => channel.id === state.channelId)
    ?? state.channels.find((channel) => channel.isDefault)
    ?? state.channels[0];

  if (state.phase === "idle") {
    return (
      <section class="thread thread--empty">
        <EmptyState icon="lan" title="Not connected" sub={state.notice || "Choose Connections in the title bar, then Connect, to join a voice server."} />
      </section>
    );
  }
  if (state.phase !== "connected" || !state.me) {
    return (
      <section class="thread thread--empty">
        <Spinner label={state.phase === "reconnecting" ? `Reconnecting to ${serverLabel(state)}` : `Connecting to ${serverLabel(state)}`} />
        <button type="button" class="button button--ghost" onClick={() => void voice.disconnect()}>Cancel</button>
      </section>
    );
  }

  const me = state.me;
  const manage = voice.can("channel.manage");
  const join = (channel: Channel) => act("Couldn't join the channel", voice.join(channel.id));

  function channelMenu(event: MouseEvent, channel: Channel) {
    const index = state.channels.indexOf(channel);
    const reorder = (by: number) => {
      const ids = state.channels.map((item) => item.id);
      [ids[index], ids[index + by]] = [ids[index + by], ids[index]];
      act("Couldn't move the channel", voice.reorderChannels(ids));
    };
    openMenu(event, [
      state.channelId === channel.id
        ? { icon: "logout", label: "Leave channel", run: () => act("Couldn't leave the channel", voice.leave()) }
        : { icon: "volume_up", label: "Join channel", disabled: state.service !== "running", run: () => join(channel) },
      "rule",
      manage && { icon: "edit", label: "Edit channel", run: () => setAsk({ kind: "channel", channel }) },
      manage && index > 0 && { icon: "arrow_upward", label: "Move up", run: () => reorder(-1) },
      manage && index < state.channels.length - 1 && { icon: "arrow_downward", label: "Move down", run: () => reorder(1) },
      manage && !channel.isDefault && { icon: "star", label: "Make default channel", run: () => act("Couldn't change the default channel", voice.updateChannel(channel.id, { isDefault: true })) },
      manage && !channel.isDefault && {
        icon: "delete",
        label: "Delete channel",
        danger: true,
        run: () => setConfirm({
          title: "Delete channel",
          body: `Delete ${channel.name} and its text history? Anyone inside is moved out.`,
          label: "Delete",
          run: () => voice.deleteChannel(channel.id),
        }),
      },
    ]);
  }

  function memberMenu(event: MouseEvent, member: Member) {
    const self = member.id === me.id;
    const reason = (title: string, action: string, run: (value: string) => Promise<unknown>) =>
      setAsk({ kind: "text", title, label: "Reason (optional)", action, optional: true, maxLength: 200, run });
    openMenu(event, [
      { icon: "person", label: "View profile", run: () => openSite(profilePath(member.id)) },
      "rule",
      !self && voice.can("member.move") && Boolean(state.channelId) && member.channelId !== state.channelId && {
        icon: "swap_horiz", label: "Move to my channel", run: () => act("Couldn't move them", voice.move(member.id, state.channelId)),
      },
      !self && voice.can("member.move") && Boolean(member.channelId) && {
        icon: "logout", label: "Remove from channel", run: () => act("Couldn't move them", voice.move(member.id, null)),
      },
      voice.can("member.mute") && {
        icon: "mic",
        label: member.serverMuted ? "Remove server mute" : "Server mute",
        run: () => act("Couldn't change the mute", voice.serverMute(member.id, !member.serverMuted)),
      },
      voice.can("role.grant") && {
        icon: "shield",
        label: member.admin ? "Remove admin" : "Make admin",
        run: () => act("Couldn't change the role", voice.setAdmin(member.id, !member.admin)),
      },
      "rule",
      !self && voice.can("member.kick") && {
        icon: "person_remove", label: "Kick", danger: true, run: () => reason(`Kick ${member.username}`, "Kick", (value) => voice.kick(member.id, value)),
      },
      !self && voice.can("member.ban") && {
        icon: "block", label: "Ban", danger: true, run: () => reason(`Ban ${member.username}`, "Ban", (value) => voice.ban(member.id, value)),
      },
    ]);
  }

  const serverMenu = (event: MouseEvent) => openMenu(event, [
    !me.admin && {
      icon: "verified_user",
      label: "Use privilege key",
      run: () => setAsk({
        kind: "text", title: "Use privilege key", label: "Privilege key", action: "Redeem", maxLength: 64,
        run: async (key) => {
          await voice.redeemKey(key);
          toast("You're an admin", `You can now manage ${serverLabel(state)}.`);
        },
      }),
    },
    manage && {
      icon: "add",
      label: "Create channel",
      run: () => setAsk({ kind: "text", title: "Create channel", label: "Channel name", action: "Create", maxLength: 40, run: (name) => voice.createChannel(name) }),
    },
    { icon: "settings", label: "Voice settings", run: () => setAsk({ kind: "settings" }) },
    "rule",
    { icon: "link_off", label: "Disconnect", danger: true, run: () => void voice.disconnect() },
  ]);

  const outside = state.members.filter((member) => !member.channelId);

  return (
    <section class="pane voice" aria-label={serverLabel(state)}>
      <header class="pane__head" onContextMenu={serverMenu}>
        <Icon name="dns" />
        <div class="pane__title">
          <strong class="voice__name">{serverLabel(state)}{me.admin && <span class="voice__badge">Admin</span>}</strong>
          <small>{state.members.length} online{state.service !== "running" && " · voice is offline, text still works"}</small>
        </div>
        {manage && (
          <button
            type="button"
            class="button button--sm"
            onClick={() => setAsk({ kind: "text", title: "Create channel", label: "Channel name", action: "Create", maxLength: 40, run: (name) => voice.createChannel(name) })}
          >
            <Icon name="add" size={16} />Channel
          </button>
        )}
        <IconButton icon="more_horiz" label="Server menu" size="md" onClick={serverMenu} />
      </header>

      <div class="voice__body">
        <nav class="voice__channels" aria-label="Channels">
          {state.channels.map((channel) => {
            const inside = state.members.filter((member) => member.channelId === channel.id);
            const mine = state.channelId === channel.id;
            const unread = state.unread[channel.id] ?? 0;
            return (
              <div class="channel" key={channel.id}>
                <button
                  type="button"
                  class={`channel__row${shown?.id === channel.id ? " is-selected" : ""}${mine ? " is-mine" : ""}`}
                  aria-current={shown?.id === channel.id ? "true" : undefined}
                  title={mine ? channel.name : `${channel.name}: double-click to join`}
                  onClick={() => setSelected(channel.id)}
                  onDblClick={() => { if (!mine) join(channel); }}
                  onContextMenu={(event) => channelMenu(event, channel)}
                >
                  <Icon name="volume_up" size={18} />
                  <span class="channel__name">{channel.name}</span>
                  {unread > 0 && <span class="count" aria-label={`${unread} unread`}>{unread > 99 ? "99+" : unread}</span>}
                </button>
                {inside.length > 0 && (
                  <ul class="channel__members">
                    {inside.map((member) => (
                      <MemberRow key={member.id} member={member} speaking={mine && state.speaking.includes(member.id)} onMenu={memberMenu} />
                    ))}
                  </ul>
                )}
              </div>
            );
          })}
          {outside.length > 0 && (
            <div class="channel">
              <p class="channel__label overline">Not in a channel</p>
              <ul class="channel__members">
                {outside.map((member) => <MemberRow key={member.id} member={member} speaking={false} onMenu={memberMenu} />)}
              </ul>
            </div>
          )}
        </nav>

        {shown ? (
          <ChannelPane key={shown.id} voice={voice} state={state} channel={shown} onJoin={() => join(shown)} onConfirm={setConfirm} />
        ) : (
          <div class="voice__main"><EmptyState icon="volume_up" title="No channels yet" sub="An admin can create the first one." /></div>
        )}
      </div>

      {ask?.kind === "text" && <TextDialog ask={ask} onClose={() => setAsk(null)} />}
      {ask?.kind === "channel" && <ChannelDialog voice={voice} channel={ask.channel} onClose={() => setAsk(null)} />}
      {ask?.kind === "settings" && <VoiceSettings voice={voice} onClose={() => setAsk(null)} />}
      {confirm && <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />}
    </section>
  );
}

function MemberRow({ member, speaking, onMenu }: { member: Member; speaking: boolean; onMenu: (event: MouseEvent, member: Member) => void }) {
  const status = [member.serverMuted && "muted by an admin", member.deafened && "deafened", member.muted && !member.deafened && "muted", speaking && "talking"].filter(Boolean).join(", ");
  return (
    <li>
      <button
        type="button"
        class={`member${speaking ? " is-speaking" : ""}`}
        aria-label={status ? `${member.username}, ${status}` : member.username}
        onClick={(event) => onMenu(event, member)}
        onContextMenu={(event) => onMenu(event, member)}
      >
        <Avatar name={member.username} src={member.avatar} size={24} round />
        <span class="member__name">{member.username}</span>
        {member.admin && <Icon name="shield" size={14} class="member__admin" />}
        {member.serverMuted && <span class="member__flag is-server"><OffIcon name="mic" size={14} /></span>}
        {!member.serverMuted && member.muted && <span class="member__flag"><OffIcon name="mic" size={14} /></span>}
        {member.deafened && <span class="member__flag"><Icon name="volume_off" size={14} /></span>}
      </button>
    </li>
  );
}

function ChannelPane({ voice, state, channel, onJoin, onConfirm }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  onJoin: () => void;
  onConfirm: (confirm: Confirm) => void;
}) {
  const text = state.text[channel.id];
  const mine = state.channelId === channel.id;
  const [draft, setDraft] = useState("");
  const [editing, setEditing] = useState<TextMessage | null>(null);
  const [sending, setSending] = useState(false);
  const scroller = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  /** Whether the list was at the bottom before the last change. */
  const pinned = useRef(true);
  /** Height before earlier messages were added, to hold the reading position. */
  const heightBefore = useRef<number | null>(null);
  const count = text?.messages.length ?? 0;

  useEffect(() => {
    voice.view(channel.id);
    voice.loadText(channel.id).catch((failure) => toastError("Couldn't load the chat", failure));
    const onFocus = () => voice.view(channel.id);
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
      voice.view(null);
    };
  }, []);

  useLayoutEffect(() => {
    const list = scroller.current;
    if (!list) return;
    if (heightBefore.current !== null) {
      list.scrollTop += list.scrollHeight - heightBefore.current;
      heightBefore.current = null;
    } else if (pinned.current) {
      list.scrollTop = list.scrollHeight;
    }
  }, [count, text?.loaded]);

  function loadEarlier() {
    heightBefore.current = scroller.current?.scrollHeight ?? null;
    voice.loadText(channel.id, true).catch((failure) => toastError("Couldn't load earlier messages", failure));
  }

  async function send() {
    const body = draft.trim();
    if (!body || sending) return;
    setSending(true);
    try {
      if (editing) await voice.editText(editing.id, body);
      else await voice.sendText(channel.id, body);
      pinned.current = true;
      setDraft("");
      setEditing(null);
    } catch (failure) {
      toastError(editing ? "Couldn't save the edit" : "Couldn't send the message", failure);
    } finally {
      setSending(false);
      field.current?.focus();
    }
  }

  function messageMenu(event: MouseEvent, message: TextMessage) {
    if (message.deleted) return;
    const own = message.author.id === state.me?.id;
    const entries: MenuEntry[] = [
      { icon: "content_copy", label: "Copy text", run: () => void copyText(message.body) },
    ];
    if (own) {
      entries.push({
        icon: "edit",
        label: "Edit",
        run: () => {
          setEditing(message);
          setDraft(message.body);
          field.current?.focus();
        },
      });
    }
    if (own || voice.can("message.moderate")) {
      entries.push("rule", {
        icon: "delete",
        label: "Delete",
        danger: true,
        run: () => onConfirm({ title: "Delete message", body: "Delete this message for everyone?", label: "Delete", run: () => voice.deleteText(message.id) }),
      });
    }
    openMenu(event, entries);
  }

  const offline = state.service !== "running";
  const shares = mine ? state.shares : [];

  return (
    <div class="voice__main">
      <div class="voice__channel-head">
        <div class="voice__channel-title">
          <strong><Icon name="volume_up" size={18} />{channel.name}</strong>
          <small>{channel.topic || `${channel.bitrate / 1000} kbps Opus${channel.screenshare ? " · screen sharing up to 1080p" : ""}`}</small>
        </div>
        {mine ? (
          <>
            <VoiceStatus state={state} />
            <button type="button" class="button button--sm" onClick={() => act("Couldn't leave the channel", voice.leave())}>Leave</button>
          </>
        ) : (
          <button type="button" class="button button--primary button--sm" disabled={offline} title={offline ? "Voice is offline on this server" : undefined} onClick={onJoin}>
            <Icon name="volume_up" size={16} />Join voice
          </button>
        )}
      </div>

      {shares.length > 0 && (
        <div class="stage" aria-label="Screen shares">
          {shares.map((share) => <ShareTile key={share.userId} share={share} />)}
        </div>
      )}

      <div
        class="chat"
        ref={scroller}
        role="log"
        aria-label={`${channel.name} text chat`}
        onScroll={(event) => {
          const list = event.currentTarget;
          pinned.current = list.scrollHeight - list.scrollTop - list.clientHeight < 48;
        }}
      >
        {text?.hasMore && (
          <button type="button" class="button button--ghost button--sm chat__earlier" disabled={text.loading} onClick={loadEarlier}>
            {text.loading ? "Loading…" : "Load earlier messages"}
          </button>
        )}
        {!text?.loaded && <Spinner label="Loading chat" />}
        {text?.loaded && count === 0 && <EmptyState icon="chat_bubble" title="No messages yet" sub={`Text in ${channel.name} stays here for everyone on the server.`} />}
        {text?.messages.map((message, index) => {
          const previous = text.messages[index - 1];
          const newDay = !previous || !sameDay(iso(previous.createdAt), iso(message.createdAt));
          const grouped = !newDay && previous.author.id === message.author.id && message.createdAt - previous.createdAt < 5 * 60_000;
          return (
            <div key={message.id}>
              {newDay && <p class="chat__day overline">{dayLabel(iso(message.createdAt))}</p>}
              <div class={`line${grouped ? " line--grouped" : ""}`} onContextMenu={(event) => messageMenu(event, message)}>
                {grouped ? <span class="line__gutter" /> : <Avatar name={message.author.username} src={message.author.avatar} size={32} round />}
                <div class="line__body">
                  {!grouped && <p class="line__meta"><strong>{message.author.username}</strong><small>{clockTime(iso(message.createdAt))}</small></p>}
                  {message.deleted
                    ? <p class="line__text line__text--gone">Message deleted</p>
                    : <p class="line__text">{message.body}{message.editedAt && <small> (edited)</small>}</p>}
                </div>
              </div>
            </div>
          );
        })}
      </div>

      <div class="chat__composer">
        {editing && (
          <p class="chat__editing">
            <Icon name="edit" size={16} />Editing your message
            <button type="button" class="link" onClick={() => { setEditing(null); setDraft(""); }}>Cancel</button>
          </p>
        )}
        <div class="chat__box">
          <textarea
            ref={field}
            rows={1}
            placeholder={`Message ${channel.name}`}
            aria-label={`Message ${channel.name}`}
            maxLength={state.messageLimit}
            value={draft}
            onInput={(event) => setDraft(event.currentTarget.value)}
            onContextMenu={(event) => openMenu(event, editEntries(event.currentTarget))}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
                event.preventDefault();
                void send();
              } else if (event.key === "Escape" && editing) {
                setEditing(null);
                setDraft("");
              }
            }}
          />
          <IconButton icon="send" label={editing ? "Save edit" : "Send message"} size="md" onClick={() => void send()} />
        </div>
      </div>
    </div>
  );
}

function VoiceStatus({ state }: { state: VoiceState }) {
  const label = { off: "Not connected", connecting: "Connecting voice", on: "Voice connected", reconnecting: "Reconnecting voice", failed: "Voice failed" }[state.media];
  return (
    <span class={`voice-status voice-status--${state.media}`} role="status" title={state.mediaError || undefined}>
      {label}
    </span>
  );
}

function ShareTile({ share }: { share: ScreenShare }) {
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => (video.current ? share.attach(video.current) : undefined), [share]);
  return (
    <figure class="stage__tile">
      <video ref={video} autoplay playsInline muted />
      <figcaption>
        <Icon name="cast" size={16} />{share.username}'s screen
        <IconButton icon="fullscreen" label={`Watch ${share.username}'s screen full screen`} onClick={() => void video.current?.requestFullscreen().catch(() => undefined)} />
      </figcaption>
    </figure>
  );
}

function TextDialog({ ask, onClose }: { ask: Extract<Ask, { kind: "text" }>; onClose: () => void }) {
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
          <input id="voice-ask-value" class="input input--lg" autoFocus autoComplete="off" maxLength={ask.maxLength} required={!ask.optional} value={value} onInput={(event) => setValue(event.currentTarget.value)} />
        </div>
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </form>
    </Dialog>
  );
}

function ChannelDialog({ voice, channel, onClose }: { voice: VoiceClient; channel: Channel; onClose: () => void }) {
  const [form, setForm] = useState({ name: channel.name, topic: channel.topic, kbps: channel.bitrate / 1000, screenshare: channel.screenshare });
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  async function save() {
    setBusy(true);
    setError("");
    try {
      await voice.updateChannel(channel.id, { name: form.name, topic: form.topic, bitrate: form.kbps * 1000, screenshare: form.screenshare });
      onClose();
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy(false);
    }
  }
  return (
    <Dialog
      title="Edit channel"
      onClose={onClose}
      footer={(
        <>
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="submit" form="voice-channel" class="button button--primary" disabled={busy}>Save</button>
        </>
      )}
    >
      <form id="voice-channel" class="voice-form" onSubmit={(event) => { event.preventDefault(); void save(); }}>
        <div class="field">
          <label for="voice-channel-name">Name</label>
          <input id="voice-channel-name" class="input input--lg" required maxLength={40} value={form.name} onInput={(event) => setForm({ ...form, name: event.currentTarget.value })} />
        </div>
        <div class="field">
          <label for="voice-channel-topic">Topic</label>
          <input id="voice-channel-topic" class="input input--lg" maxLength={200} value={form.topic} onInput={(event) => setForm({ ...form, topic: event.currentTarget.value })} />
        </div>
        <div class="field">
          <label for="voice-channel-quality">Voice quality: {form.kbps} kbps</label>
          <input id="voice-channel-quality" type="range" min={16} max={128} step={8} value={form.kbps} onInput={(event) => setForm({ ...form, kbps: Number(event.currentTarget.value) })} />
          <small>Opus. 64 kbps suits speech; higher uses more bandwidth for everyone in the channel. Applies the next time someone joins.</small>
        </div>
        <label class="switch">
          <input type="checkbox" role="switch" checked={form.screenshare} onChange={(event) => setForm({ ...form, screenshare: event.currentTarget.checked })} />
          <span class="switch__track" />
          <span class="switch__text"><span>Screen sharing</span><small>Up to 1080p at 30 frames a second</small></span>
        </label>
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </form>
    </Dialog>
  );
}

/** Microphone and speaker choices. Device names appear once the microphone has been allowed. */
export function VoiceSettings({ voice, onClose }: { voice: VoiceClient; onClose: () => void }) {
  const [prefs, setPrefs] = useState<VoicePrefs>(loadVoicePrefs);
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  useEffect(() => {
    const load = () => void navigator.mediaDevices?.enumerateDevices().then(setDevices, () => undefined);
    load();
    navigator.mediaDevices?.addEventListener("devicechange", load);
    return () => navigator.mediaDevices?.removeEventListener("devicechange", load);
  }, []);
  const change = (next: VoicePrefs) => {
    setPrefs(next);
    saveVoicePrefs(next);
  };
  const options = (kind: MediaDeviceKind) => devices.filter((device) => device.kind === kind && device.deviceId && device.deviceId !== "default");
  const toggle = (key: "noiseSuppression" | "echoCancellation", label: string, hint: string) => (
    <label class="switch">
      <input type="checkbox" role="switch" checked={prefs[key]} onChange={(event) => change({ ...prefs, [key]: event.currentTarget.checked })} />
      <span class="switch__track" />
      <span class="switch__text"><span>{label}</span><small>{hint}</small></span>
    </label>
  );
  return (
    <Dialog title="Voice settings" onClose={onClose} footer={<button type="button" class="button button--primary" onClick={onClose}>Done</button>}>
      <div class="voice-form">
        <div class="field">
          <label for="voice-input">Microphone</label>
          <select id="voice-input" class="input input--lg" value={prefs.inputId} onChange={(event) => { change({ ...prefs, inputId: event.currentTarget.value }); voice.useDevice("audioinput", event.currentTarget.value); }}>
            <option value="">System default</option>
            {options("audioinput").map((device, index) => <option key={device.deviceId} value={device.deviceId}>{device.label || `Microphone ${index + 1}`}</option>)}
          </select>
        </div>
        <div class="field">
          <label for="voice-output">Speakers</label>
          <select id="voice-output" class="input input--lg" value={prefs.outputId} onChange={(event) => { change({ ...prefs, outputId: event.currentTarget.value }); voice.useDevice("audiooutput", event.currentTarget.value); }}>
            <option value="">System default</option>
            {options("audiooutput").map((device, index) => <option key={device.deviceId} value={device.deviceId}>{device.label || `Speakers ${index + 1}`}</option>)}
          </select>
        </div>
        {toggle("noiseSuppression", "Noise suppression", "Filters keyboard and background noise. Applies the next time you join a channel.")}
        {toggle("echoCancellation", "Echo cancellation", "Stops your speakers feeding back into your microphone.")}
      </div>
    </Dialog>
  );
}
