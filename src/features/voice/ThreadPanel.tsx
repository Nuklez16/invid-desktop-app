// Threads (community.md section 7): the list of a channel's threads, the
// dialog that starts one, and an open thread beside its channel with its own
// window of history, message box and controls. A thread's text is sealed
// with its own epochs, keyed by its id.

import { useEffect, useRef, useState } from "preact/hooks";
import type { Confirm } from "../../components/confirm";
import { relativeTimeInline } from "../../components/time";
import { Dialog, errorMessage, Icon, IconButton, Spinner } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import { byActivity } from "../../services/voice/threads";
import type { Channel, TextMessage, Thread } from "../../services/voice/types";
import { textOf } from "./Chat";
import { ChannelComposer, useAttachments } from "./ChannelComposer";
import { ChannelMessages } from "./ChannelMessages";
import { useConversation } from "./useConversation";
import { act, iso } from "./util";

/** The most a thread's name can be. */
const NAME_MAX = 100;

/** A thread's name from the message it starts from: its first words, cut at a word. */
export function threadNameFrom(body: string, fallback = "New thread"): string {
  const flat = body.replace(/<@&?[\w-]+>/g, "").replace(/\s+/g, " ").trim();
  if (!flat) return fallback;
  if (flat.length <= 40) return flat;
  const cut = flat.slice(0, 40);
  const space = cut.lastIndexOf(" ");
  return `${(space > 15 ? cut.slice(0, space) : cut).trim()}…`;
}

const activity = (thread: Pick<Thread, "count" | "lastAt">) =>
  `${thread.count} ${thread.count === 1 ? "message" : "messages"}${thread.lastAt ? ` · last ${relativeTimeInline(iso(thread.lastAt))}` : ""}`;

/** Asks for a new thread's name; from a message, its first words to start with. */
export function CreateThreadDialog({ voice, channel, message, onCreated, onClose }: {
  voice: VoiceClient;
  channel: Channel;
  message: TextMessage | null;
  onCreated: (thread: Thread) => void;
  onClose: () => void;
}) {
  const [name, setName] = useState(() => (message ? threadNameFrom(textOf(message.body, message.plain).body) : ""));
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  async function create() {
    const clean = name.trim();
    if (!clean) return;
    setBusy(true);
    setError("");
    try {
      onCreated(await voice.createThread(channel.id, clean, message?.id));
      onClose();
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy(false);
    }
  }
  return (
    <Dialog
      title="Create thread"
      onClose={onClose}
      footer={(
        <>
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="submit" form="voice-thread" class="button button--primary" disabled={busy || !name.trim()}>Create</button>
        </>
      )}
    >
      <form id="voice-thread" class="voice-form" onSubmit={(event) => { event.preventDefault(); void create(); }}>
        <div class="field">
          <label for="voice-thread-name">Thread name</label>
          <input id="voice-thread-name" class="input input--lg" data-autofocus autoComplete="off" maxLength={NAME_MAX} required value={name} onInput={(event) => setName(event.currentTarget.value)} />
        </div>
        <p class="muted">{message ? "The thread starts from this message, in its own conversation beside the channel." : `A conversation of its own beside ${channel.name}.`}</p>
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </form>
    </Dialog>
  );
}

/** A channel's threads beside its chat: the open ones, or the archived ones. */
export function ThreadsPanel({ voice, state, channel, onOpen, onCreate, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  onOpen: (thread: Thread) => void;
  onCreate: () => void;
  onClose: () => void;
}) {
  const [archived, setArchived] = useState(false);
  const [loaded, setLoaded] = useState<Record<string, boolean>>({});
  const key = `${channel.id}:${archived}`;
  useEffect(() => {
    let live = true;
    voice.listThreads(channel.id, archived).then(() => { if (live) setLoaded((current) => ({ ...current, [key]: true })); }, (failure) => {
      if (live) setLoaded((current) => ({ ...current, [key]: true }));
      act("Couldn't load the threads", Promise.reject(failure));
    });
    return () => { live = false; };
  }, [key]);
  // Live: the `thread` event keeps state.threads current.
  const threads = Object.values(state.threads).filter((thread) => thread.parentId === channel.id && thread.archived === archived).sort(byActivity);
  const mayCreate = voice.canIn(channel.id, "thread.create") && voice.canIn(channel.id, "text.send");
  return (
    <aside class="vside" aria-label="Threads">
      <header class="vside__head">
        <Icon name="forum" size={18} />
        <strong>Threads</strong>
        {mayCreate && <IconButton icon="add" label="Create thread" onClick={onCreate} />}
        <IconButton icon="close" label="Close threads" onClick={onClose} />
      </header>
      <div class="vside__tabs" role="group" aria-label="Show threads">
        <button type="button" class="vchip" aria-pressed={!archived} onClick={() => setArchived(false)}>Open</button>
        <button type="button" class="vchip" aria-pressed={archived} onClick={() => setArchived(true)}><Icon name="archive" size={14} />Archived</button>
      </div>
      <div class="vside__list">
        {!loaded[key] && threads.length === 0 && <Spinner label="Loading threads" />}
        {loaded[key] && threads.length === 0 && <p class="vside__empty">{archived ? "No archived threads." : `No open threads in ${channel.name}.`}</p>}
        {threads.map((thread) => (
          <button type="button" key={thread.id} class="vthread-item" onClick={() => onOpen(thread)}>
            <span class="vthread-item__name">
              <Icon name="forum" size={16} />{thread.name}
              {thread.locked && <Icon name="lock" size={14} />}
            </span>
            <small>{activity(thread)}</small>
          </button>
        ))}
      </div>
    </aside>
  );
}

/** An open thread beside its channel: its own chat and message box, and its controls. */
export function ThreadPanel({ voice, state, channel, thread, onConfirm, onClose }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  thread: Thread;
  onConfirm: (confirm: Confirm) => void;
  onClose: () => void;
}) {
  const conversation = useConversation({ voice, state, place: { channelId: thread.id, parentId: channel.id, thread: true }, onConfirm });
  const attachments = useAttachments(voice, thread.id);
  const drafts = useRef(new Map<string, string>());
  const manage = conversation.manage;
  const creator = thread.creatorId === state.me?.id;
  const mayArchive = manage || (creator && !thread.locked);

  useEffect(() => {
    voice.viewThread(thread.id);
    voice.loadText(thread.id).catch((failure) => act("Couldn't load the thread", Promise.reject(failure)));
    return () => voice.viewThread(null);
  }, [thread.id]);

  const closed = thread.locked && !manage ? "This thread is locked. Only people who manage messages can post in it." : null;

  return (
    <aside class="vthread" aria-label={`Thread ${thread.name}`}>
      <header class="vthread__head">
        <Icon name="forum" size={18} />
        <span class="vthread__title">
          <strong>{thread.name}</strong>
          <small>
            {thread.archived && <><Icon name="archive" size={13} />Archived · </>}
            {thread.locked && <><Icon name="lock" size={13} />Locked · </>}
            {activity(thread)}
          </small>
        </span>
        {mayArchive && (
          <IconButton
            icon={thread.archived ? "unarchive" : "archive"}
            label={thread.archived ? "Unarchive thread" : "Archive thread"}
            onClick={() => act(thread.archived ? "Couldn't unarchive the thread" : "Couldn't archive the thread", voice.updateThread(thread.id, { archived: !thread.archived }))}
          />
        )}
        {manage && (
          <IconButton
            icon={thread.locked ? "lock_open" : "lock"}
            label={thread.locked ? "Unlock thread" : "Lock thread"}
            onClick={() => act(thread.locked ? "Couldn't unlock the thread" : "Couldn't lock the thread", voice.updateThread(thread.id, { locked: !thread.locked }))}
          />
        )}
        <IconButton icon="close" label="Close thread" onClick={onClose} />
      </header>
      {thread.archived && !closed && <p class="vthread__note" role="status"><Icon name="archive" size={16} />This thread is archived. Sending a message opens it again.</p>}
      <ChannelMessages
        voice={voice}
        state={state}
        channelId={thread.id}
        name={thread.name}
        editing={conversation.editing}
        reactingId={conversation.reactingId}
        actions={conversation.actions}
        onDropFiles={attachments.attach}
      />
      <ChannelComposer
        key={thread.id}
        voice={voice}
        state={state}
        place={{ channelId: thread.id, parentId: channel.id, label: thread.name, closed }}
        field={conversation.field}
        draft={drafts.current.get(thread.id) ?? ""}
        onDraft={(text) => drafts.current.set(thread.id, text)}
        attachments={attachments}
        replying={conversation.replying}
        onCancelReply={() => conversation.setReplying(null)}
        onSent={() => conversation.setReplying(null)}
        onEditLast={conversation.editLast}
      />
      {conversation.overlays}
    </aside>
  );
}

/** Shown while a thread from a message is looked up. */
export function ThreadLoading({ onClose }: { onClose: () => void }) {
  return (
    <aside class="vthread" aria-label="Thread">
      <header class="vthread__head"><Icon name="forum" size={18} /><span class="vthread__title"><strong>Thread</strong></span><IconButton icon="close" label="Close thread" onClick={onClose} /></header>
      <Spinner label="Loading thread" />
    </aside>
  );
}
