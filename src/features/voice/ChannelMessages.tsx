import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { DELETED_TEXT } from "../../components/confirm";
import { clockTime, dayLabel, sameDay } from "../../components/time";
import { toastError } from "../../components/toast";
import { Avatar, EmptyState, Icon, Spinner } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import type { Channel, MediaItem, TextMessage } from "../../services/voice/types";
import {
  AttachmentView, Gallery, MessageTools, nameColor, Reactions, ReplyPreview, RichText, sealedText, shownAttachments, textOf,
} from "./Chat";
import { iso } from "./util";

/** What a line in the chat can ask the channel to do. */
export interface LineActions {
  menu(event: MouseEvent, message: TextMessage): void;
  reply(message: TextMessage): void;
  edit(message: TextMessage): void;
  remove(message: TextMessage, skipConfirm: boolean): void;
  react(message: TextMessage, emoji: string, on: boolean): void;
  toggleReaction(message: TextMessage, emoji: string): void;
  pickReaction(message: TextMessage, anchor: HTMLElement): void;
  jump(id: number): void;
  openImages(images: MediaItem[], index: number): void;
}

/** The message being edited in place, and its text so far. */
export interface Editing {
  message: TextMessage;
  draft: string;
  setDraft(text: string): void;
  save(): void;
  cancel(): void;
}

/**
 * A channel's text: the messages, newest at the bottom and kept there while
 * the reader is at the bottom, even as pictures decrypt and grow. Files
 * dropped on it are attached to the next message.
 */
export function ChannelMessages({ voice, state, channel, scroller, pinned, editing, reactingId, flash, actions, onDropFiles }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  scroller: { current: HTMLDivElement | null };
  /** Whether the list is at the bottom, so new content keeps it there. */
  pinned: { current: boolean };
  editing: Editing | null;
  reactingId: number | undefined;
  flash: number | null;
  actions: LineActions;
  onDropFiles: (files: FileList) => void;
}) {
  const text = state.text[channel.id];
  const count = text?.messages.length ?? 0;
  const [dropping, setDropping] = useState(false);
  /** Height before earlier messages were asked for, to hold the reading position. */
  const heightBefore = useRef<number | null>(null);
  const lastCount = useRef(count);

  // After every change: hold the place when earlier messages arrive, otherwise
  // stay at the bottom if that is where the reader was.
  useLayoutEffect(() => {
    const list = scroller.current;
    const grew = count !== lastCount.current;
    lastCount.current = count;
    if (!list) return;
    if (heightBefore.current !== null) {
      if (grew) {
        list.scrollTop += list.scrollHeight - heightBefore.current;
        heightBefore.current = null;
      } else if (text && !text.loading) {
        heightBefore.current = null;
      }
      return;
    }
    if (pinned.current) list.scrollTop = list.scrollHeight;
  });

  // Pictures and videos decrypt and load after their message shows, and the
  // list shrinks when the attachment tray opens: neither renders this.
  useEffect(() => {
    const list = scroller.current;
    if (!list) return undefined;
    const keep = () => {
      if (pinned.current && heightBefore.current === null) list.scrollTop = list.scrollHeight;
    };
    list.addEventListener("load", keep, true);
    list.addEventListener("loadedmetadata", keep, true);
    const observer = new ResizeObserver(keep);
    observer.observe(list);
    return () => {
      list.removeEventListener("load", keep, true);
      list.removeEventListener("loadedmetadata", keep, true);
      observer.disconnect();
    };
  }, []);

  function loadEarlier() {
    heightBefore.current = scroller.current?.scrollHeight ?? null;
    voice.loadText(channel.id, true).catch((failure) => toastError("Couldn't load earlier messages", failure));
  }

  return (
    <div
      class={`chat${dropping ? " is-dropping" : ""}`}
      ref={scroller}
      onDragOver={(event) => {
        if (!event.dataTransfer?.types.includes("Files")) return;
        event.preventDefault();
        setDropping(true);
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDropping(false);
      }}
      onDrop={(event) => {
        setDropping(false);
        if (!event.dataTransfer?.files.length) return;
        event.preventDefault();
        onDropFiles(event.dataTransfer.files);
      }}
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
        const grouped = !newDay && !message.replyTo && previous.author.id === message.author.id && message.createdAt - previous.createdAt < 5 * 60_000;
        return (
          <div key={message.id}>
            {newDay && <p class="chat__day overline">{dayLabel(iso(message.createdAt))}</p>}
            <ChannelLine
              voice={voice}
              state={state}
              message={message}
              grouped={grouped}
              editing={editing?.message.id === message.id ? editing : null}
              reacting={reactingId === message.id}
              flash={flash === message.id}
              actions={actions}
            />
          </div>
        );
      })}
    </div>
  );
}

/**
 * One message. It can take keyboard focus, which shows its actions and lets
 * the context-menu key or Shift+F10 open its menu.
 */
function ChannelLine({ voice, state, message, grouped, editing, reacting, flash, actions }: {
  voice: VoiceClient;
  state: VoiceState;
  message: TextMessage;
  grouped: boolean;
  editing: Editing | null;
  reacting: boolean;
  flash: boolean;
  actions: LineActions;
}) {
  const own = message.author.id === state.me?.id;
  const mayDelete = own || voice.can("message.moderate");
  const shown = shownAttachments(message);
  const images = shown.filter((item) => item.kind === "image");
  const media = shown.filter((item) => item.kind !== "image");
  const read = textOf(message.body, message.plain);
  // A reply to you stands out, as a mention does in Discord.
  const forMe = !own && message.replyTo?.author.id === state.me?.id && !message.replyTo?.deleted;
  const classes = ["line", grouped && "line--grouped", forMe && "is-for-me", flash && "is-flash", editing && "is-editing", reacting && "is-active"].filter(Boolean).join(" ");
  return (
    <div class={classes} data-message={message.id} tabIndex={0} onContextMenu={(event) => actions.menu(event, message)}>
      {message.replyTo && <ReplyPreview reply={message.replyTo} me={state.me?.id} onJump={actions.jump} />}
      <div class="line__row">
        {grouped
          ? <span class="line__gutter"><small>{clockTime(iso(message.createdAt))}</small></span>
          : <Avatar name={message.author.username} src={message.author.avatar} size={32} round />}
        <div class="line__body">
          {!grouped && <p class="line__meta"><strong style={{ color: nameColor(message.author.id, state.me?.id) }}>{message.author.username}</strong><small title={new Date(message.createdAt).toLocaleString()}>{clockTime(iso(message.createdAt))}</small></p>}
          {message.deleted && <p class="line__text line__text--gone">{DELETED_TEXT}</p>}
          {!message.deleted && editing && <EditBox editing={editing} limit={state.messageLimit} />}
          {!message.deleted && !editing && (read.state === "waiting" || read.state === "failed") && (
            <p class="line__text line__text--sealed">{sealedText(read)}</p>
          )}
          {!message.deleted && !editing && read.body && (
            <p class="line__text">
              <RichText body={read.body} emojis={state.emojis} voice={voice} />
              {message.editedAt && <small class="line__edited" title={`Edited ${new Date(message.editedAt).toLocaleString()}`}> (edited)</small>}
            </p>
          )}
          {!message.deleted && read.state === "plain" && (
            <small class="line__flag" title="Sent before this server encrypted messages">Not encrypted</small>
          )}
          {!message.deleted && read.state === "ok" && !read.verified && (
            <small class="line__flag is-warning" title="The message decrypted, but its signature didn't match a known device of its author"><Icon name="warning" size={14} />Sender couldn't be verified</small>
          )}
          {!message.deleted && images.length > 0 && <Gallery images={images} voice={voice} onOpen={(index) => actions.openImages(images, index)} />}
          {!message.deleted && media.length > 0 && (
            <div class="line__attachments">
              {media.map((attachment) => <AttachmentView key={attachment.id} attachment={attachment} voice={voice} />)}
            </div>
          )}
          {!message.deleted && (
            <Reactions
              reactions={message.reactions}
              state={state}
              voice={voice}
              onReact={(emoji, on) => actions.react(message, emoji, on)}
              onAdd={(anchor) => actions.pickReaction(message, anchor)}
            />
          )}
        </div>
      </div>
      {!message.deleted && !editing && (
        <MessageTools
          message={message}
          own={own && (read.state === "ok" || read.state === "plain")}
          mayDelete={mayDelete}
          state={state}
          onReact={(emoji) => actions.toggleReaction(message, emoji)}
          onPicker={(anchor) => actions.pickReaction(message, anchor)}
          onReply={() => actions.reply(message)}
          onEdit={() => actions.edit(message)}
          onDelete={(skip) => actions.remove(message, skip)}
          onMore={(event) => actions.menu(event, message)}
        />
      )}
    </div>
  );
}

/** Editing a message where it is: Enter saves, Escape cancels. */
function EditBox({ editing, limit }: { editing: Editing; limit: number }) {
  return (
    <div class="line__edit">
      <textarea
        class="input"
        aria-label="Edit message"
        rows={1}
        maxLength={limit}
        value={editing.draft}
        ref={(box) => {
          if (box && document.activeElement !== box && !box.dataset.focused) {
            box.dataset.focused = "1";
            box.focus();
            box.setSelectionRange(box.value.length, box.value.length);
          }
        }}
        onInput={(event) => editing.setDraft(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.stopPropagation();
            editing.cancel();
          } else if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
            event.preventDefault();
            editing.save();
          }
        }}
      />
      <small>
        Escape to <button type="button" class="link" onClick={editing.cancel}>cancel</button>
        {" · "}Enter to <button type="button" class="link" onClick={editing.save}>save</button>
      </small>
    </div>
  );
}
