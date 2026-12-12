// What a channel's chat and a thread's chat share: replying, editing in
// place, reactions, deletes, pins and the message menu, with the reaction
// picker and image viewer that float over them.

import type { ComponentChildren } from "preact";
import { useRef, useState } from "preact/hooks";
import { deleteMessageConfirm, type Confirm } from "../../components/confirm";
import { copyText, openMenu, type MenuEntry } from "../../components/contextMenu";
import { toastError } from "../../components/toast";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import type { MediaItem, TextMessage, ThreadRef } from "../../services/voice/types";
import { Lightbox, ReactionPicker, textOf } from "./Chat";
import type { Editing, LineActions } from "./ChannelMessages";
import { act } from "./util";

export const readable = (message: TextMessage) => {
  const state = textOf(message.body, message.plain).state;
  return state === "ok" || state === "plain";
};

/** Where a conversation's permissions come from: its own channel, or a thread's channel. */
export interface ConversationPlace {
  /** The channel or thread id the messages are in. */
  channelId: string;
  /** The channel whose permissions apply (a thread's channel). */
  parentId: string;
  /** Whether this is a thread (no threads start inside one). */
  thread: boolean;
}

export interface Conversation {
  actions: LineActions;
  editing: Editing | null;
  reactingId: number | undefined;
  replying: TextMessage | null;
  setReplying(message: TextMessage | null): void;
  /** The message box, for focus after a reply or an edit. */
  field: { current: HTMLTextAreaElement | null };
  /** Up in an empty box: edit your last message. Says whether there was one. */
  editLast(): boolean;
  /** The reaction picker and image viewer, to render once. */
  overlays: ComponentChildren;
  /** Whether this person may pin, unpin and manage threads here. */
  manage: boolean;
}

export function useConversation({ voice, state, place, onConfirm, onCreateThread, onOpenThread }: {
  voice: VoiceClient;
  state: VoiceState;
  place: ConversationPlace;
  onConfirm: (confirm: Confirm) => void;
  /** "Create thread" on a message; absent inside a thread. */
  onCreateThread?: (message: TextMessage) => void;
  onOpenThread?: (ref: ThreadRef) => void;
}): Conversation {
  const { channelId, parentId } = place;
  const [editing, setEditing] = useState<TextMessage | null>(null);
  const [editDraft, setEditDraft] = useState("");
  const [opened, setOpened] = useState<{ images: MediaItem[]; index: number } | null>(null);
  const [replying, setReplying] = useState<TextMessage | null>(null);
  const [reacting, setReacting] = useState<{ message: TextMessage; anchor: HTMLElement } | null>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  const manage = voice.canIn(parentId, "text.manage");
  const mayThread = !place.thread && Boolean(onCreateThread) && voice.canIn(parentId, "thread.create") && voice.canIn(parentId, "text.send");

  /** The full menu (right-click), or with `rest` only what the hover toolbar doesn't show (its More). */
  function messageMenu(event: MouseEvent, message: TextMessage, rest = false) {
    if (message.deleted) return;
    const own = message.author.id === state.me?.id;
    const anchor = event.currentTarget as HTMLElement;
    const read = textOf(message.body, message.plain);
    const entries: (MenuEntry | false | null | undefined)[] = [
      !rest && { icon: "mood", label: "Add reaction", run: () => setReacting({ message, anchor }) },
      !rest && { icon: "reply", label: "Reply", run: () => startReply(message) },
      !rest && own && readable(message) && { icon: "edit", label: "Edit message", run: () => startEdit(message) },
      Boolean(read.body) && { icon: "content_copy", label: "Copy text", run: () => void copyText(read.body) },
      manage && (message.pinnedAt
        ? { icon: "push_pin", label: "Unpin message", run: () => pin(message, false) }
        : { icon: "push_pin", label: "Pin message", run: () => pin(message, true) }),
      message.thread && onOpenThread
        ? { icon: "forum", label: "Open thread", run: () => onOpenThread(message.thread!) }
        : mayThread && { icon: "forum", label: "Create thread", run: () => onCreateThread!(message) },
    ];
    if (own || manage) entries.push("rule", { icon: "delete", label: "Delete message", danger: true, run: (click) => remove(message, click.shiftKey) });
    openMenu(event, entries);
  }

  function pin(message: TextMessage, on: boolean) {
    act(on ? "Couldn't pin the message" : "Couldn't unpin the message", voice.pin(message.id, on));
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

  function editLast(): boolean {
    const last = [...(state.text[channelId]?.messages ?? [])].reverse().find((item) => item.author.id === state.me?.id && !item.deleted && readable(item));
    if (last) startEdit(last);
    return Boolean(last);
  }

  const actions: LineActions = {
    menu: (event, message) => messageMenu(event, message),
    more: (event, message) => messageMenu(event, message, true),
    reply: startReply,
    edit: startEdit,
    remove,
    react,
    toggleReaction,
    pickReaction: (message, anchor) => setReacting({ message, anchor }),
    // A reply's original, loaded around it when it is further back than the window.
    jump: (id) => act("Couldn't show that message", voice.jumpTo(channelId, id)),
    openImages: (images, index) => setOpened({ images, index }),
    openThread: onOpenThread,
  };
  const editingLine: Editing | null = editing && { message: editing, draft: editDraft, setDraft: setEditDraft, save: () => void saveEdit(), cancel: cancelEdit };

  const overlays = (
    <>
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
    </>
  );

  return { actions, editing: editingLine, reactingId: reacting?.message.id, replying, setReplying, field, editLast, overlays, manage };
}
