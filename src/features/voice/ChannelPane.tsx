import { useEffect, useRef, useState } from "preact/hooks";
import { deleteMessageConfirm, type Confirm } from "../../components/confirm";
import { copyText, openMenu, type MenuEntry } from "../../components/contextMenu";
import { toast, toastError } from "../../components/toast";
import { Icon } from "../../components/ui";
import { loadVoicePrefs, saveVoicePrefs } from "../../services/voice/bookmarks";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import type { Channel, MediaItem, TextMessage } from "../../services/voice/types";
import { Lightbox, qualityText, ReactionPicker, ServerLogPanel, signalLevel, textOf, unseen } from "./Chat";
import { ChannelComposer, useAttachments } from "./ChannelComposer";
import { ChannelHeader, Stage } from "./ChannelHeader";
import { ChannelMessages, type Editing, type LineActions } from "./ChannelMessages";
import { act } from "./util";

const readable = (message: TextMessage) => {
  const state = textOf(message.body, message.plain).state;
  return state === "ok" || state === "plain";
};

/**
 * One channel on screen: its header, screen shares, chat and message box, and
 * the server log beside them. Replies, edits in place, reactions and deletes
 * are handled here.
 */
export function ChannelPane({ voice, state, channel, draft, onDraft, onJoin, onFiles, onConfirm }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  draft: string;
  onDraft: (text: string) => void;
  onJoin: () => void;
  onFiles: () => void;
  onConfirm: (confirm: Confirm) => void;
}) {
  const text = state.text[channel.id];
  const mine = state.channelId === channel.id;
  const [editing, setEditing] = useState<TextMessage | null>(null);
  const [editDraft, setEditDraft] = useState("");
  const [opened, setOpened] = useState<{ images: MediaItem[]; index: number } | null>(null);
  const [replying, setReplying] = useState<TextMessage | null>(null);
  /** The reaction picker, and the message and button it belongs to. */
  const [reacting, setReacting] = useState<{ message: TextMessage; anchor: HTMLElement } | null>(null);
  const [flash, setFlash] = useState<number | null>(null);
  /** The last log entry seen with the log open, for the badge on its button. */
  const [seenSeq, setSeenSeq] = useState(0);
  const [showLog, setShowLog] = useState(() => loadVoicePrefs().showLog);
  const scroller = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  /** Whether the list was at the bottom before the last change. */
  const pinned = useRef(true);
  const attachments = useAttachments(voice, channel.id);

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

  function messageMenu(event: MouseEvent, message: TextMessage) {
    if (message.deleted) return;
    const own = message.author.id === state.me?.id;
    const anchor = event.currentTarget as HTMLElement;
    const read = textOf(message.body, message.plain);
    const entries: MenuEntry[] = [
      { icon: "mood", label: "Add reaction", run: () => setReacting({ message, anchor }) },
      { icon: "reply", label: "Reply", run: () => startReply(message) },
      own && readable(message) && { icon: "edit", label: "Edit message", run: () => startEdit(message) },
      read.body && { icon: "content_copy", label: "Copy text", run: () => void copyText(read.body) },
    ].filter(Boolean) as MenuEntry[];
    if (own || voice.can("message.moderate")) {
      entries.push("rule", { icon: "delete", label: "Delete message", danger: true, run: (click) => remove(message, click.shiftKey) });
    }
    openMenu(event, entries);
  }

  function startReply(message: TextMessage) {
    setReplying(message);
    setEditing(null);
    field.current?.focus();
  }

  function startEdit(message: TextMessage) {
    // Text that can't be read can't be edited: there is nothing to start from.
    if (!readable(message)) return;
    setEditing(message);
    setEditDraft(textOf(message.body, message.plain).body);
  }

  function cancelEdit() {
    setEditing(null);
    field.current?.focus();
  }

  async function saveEdit() {
    if (!editing) return;
    const body = editDraft.trim();
    if (body === textOf(editing.body, editing.plain).body) return cancelEdit();
    // Emptied, a message with nothing else in it is deleted instead, as Discord asks.
    if (!body && editing.attachments.length === 0) {
      const message = editing;
      setEditing(null);
      return remove(message, false);
    }
    try {
      await voice.editText(editing, body);
      cancelEdit();
    } catch (failure) {
      toastError("Couldn't edit the message", failure);
    }
  }

  function remove(message: TextMessage, skipConfirm: boolean) {
    const run = () => voice.deleteText(message.id);
    if (skipConfirm) return act("Couldn't delete the message", run());
    onConfirm(deleteMessageConfirm(run));
  }

  function react(message: TextMessage, emoji: string, on: boolean) {
    act("Couldn't react", voice.react(message, emoji, on));
  }

  function toggleReaction(message: TextMessage, emoji: string) {
    const me = state.me?.id;
    const reacted = me !== undefined && message.reactions.some((reaction) => reaction.emoji === emoji && reaction.userIds.includes(me));
    react(message, emoji, !reacted);
  }

  /** Scrolls to the message a reply answers and lights it up. */
  function jumpTo(id: number) {
    const target = scroller.current?.querySelector(`[data-message="${id}"]`);
    if (!target) return toast("Further back", "That message is further back in the chat. Load earlier messages to see it.");
    target.scrollIntoView({ block: "center", behavior: "smooth" });
    setFlash(id);
    window.setTimeout(() => setFlash((current) => (current === id ? null : current)), 1_600);
  }

  /** Up in an empty box edits your last message, as in Discord. */
  function editLast(): boolean {
    const last = [...(text?.messages ?? [])].reverse().find((item) => item.author.id === state.me?.id && !item.deleted && readable(item));
    if (last) startEdit(last);
    return Boolean(last);
  }

  const actions: LineActions = {
    menu: messageMenu,
    reply: startReply,
    edit: startEdit,
    remove,
    react,
    toggleReaction,
    pickReaction: (message, anchor) => setReacting({ message, anchor }),
    jump: jumpTo,
    openImages: (images, index) => setOpened({ images, index }),
  };
  const editingLine: Editing | null = editing && { message: editing, draft: editDraft, setDraft: setEditDraft, save: () => void saveEdit(), cancel: cancelEdit };

  const myQuality = state.me ? state.quality[state.me.id] : undefined;
  const shaky = mine && state.media === "on" && signalLevel(myQuality) === 1;
  const lastSeq = state.log.at(-1)?.seq ?? 0;
  // While the log is open everything in it counts as seen.
  useEffect(() => {
    if (showLog) setSeenSeq(lastSeq);
  }, [showLog, lastSeq]);
  const newInLog = showLog ? 0 : unseen(state.log, seenSeq);

  function toggleLog(open: boolean) {
    setShowLog(open);
    saveVoicePrefs({ ...loadVoicePrefs(), showLog: open });
  }

  return (
    <div class="voice__main">
      <ChannelHeader voice={voice} state={state} channel={channel} showLog={showLog} newInLog={newInLog} onLog={toggleLog} onFiles={onFiles} onJoin={onJoin} />

      {shaky && myQuality && (
        <div class="alert alert--danger vshaky" role="alert">
          <Icon name="warning" size={18} />Your connection is unstable. {qualityText(myQuality)}.
        </div>
      )}

      <div class="voice__body">
        <div class="voice__column">
          <Stage voice={voice} shares={mine ? state.shares : []} />
          <ChannelMessages
            voice={voice}
            state={state}
            channel={channel}
            scroller={scroller}
            pinned={pinned}
            editing={editingLine}
            reactingId={reacting?.message.id}
            flash={flash}
            actions={actions}
            onDropFiles={attachments.attach}
          />
          <ChannelComposer
            voice={voice}
            state={state}
            channel={channel}
            field={field}
            draft={draft}
            onDraft={onDraft}
            attachments={attachments}
            replying={replying}
            onCancelReply={() => setReplying(null)}
            onSent={() => {
              pinned.current = true;
              setReplying(null);
            }}
            onEditLast={editLast}
          />
        </div>
        {showLog && <ServerLogPanel state={state} voice={voice} onClose={() => toggleLog(false)} />}
      </div>
      {opened && <Lightbox images={opened.images} start={opened.index} voice={voice} onClose={() => setOpened(null)} />}
      {reacting && (
        <ReactionPicker
          anchor={reacting.anchor}
          state={state}
          voice={voice}
          onPick={(emoji) => {
            toggleReaction(reacting.message, emoji);
            setReacting(null);
          }}
          onClose={() => setReacting(null)}
        />
      )}
    </div>
  );
}
