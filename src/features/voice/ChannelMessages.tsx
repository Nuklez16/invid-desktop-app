import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { nameColour } from "../../services/voice/permissions";
import { DELETED_TEXT } from "../../components/confirm";
import { clockTime, dayLabel, relativeTimeInline, sameDay } from "../../components/time";
import { scrollPlaces, topOnScreen } from "../../components/scrollPlace";
import { toastError } from "../../components/toast";
import { SpellLayer } from "../../components/spellcheck";
import { Avatar, EmptyState, Icon, Spinner } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import { mentionsEqual, mentionsMe, tokenizeMentions, type MentionResolver, type MentionSelf } from "../../services/voice/mentions";
import { firstUnread, unreadCount } from "../../services/voice/paging";
import type { MediaItem, TextMessage, ThreadRef } from "../../services/voice/types";
import {
  AttachmentView, Gallery, MessageTools, Reactions, ReplyPreview, RichText, sealedText, shownAttachments, textOf,
} from "./Chat";
import { MENTION_LINE_CLASS, MentionText, useMentionResolver } from "./MentionPicker";
import { iso } from "./util";

/** What a line in the chat can ask the channel to do. */
export interface LineActions {
  /** The full menu, on right-click. */
  menu(event: MouseEvent, message: TextMessage): void;
  /** The hover toolbar's More: what the toolbar doesn't already show. */
  more(event: MouseEvent, message: TextMessage): void;
  reply(message: TextMessage): void;
  edit(message: TextMessage): void;
  remove(message: TextMessage, skipConfirm: boolean): void;
  react(message: TextMessage, emoji: string, on: boolean): void;
  toggleReaction(message: TextMessage, emoji: string): void;
  pickReaction(message: TextMessage, anchor: HTMLElement): void;
  /** Shows the message a reply answers, loading around it when needed. */
  jump(id: number): void;
  openImages(images: MediaItem[], index: number): void;
  /** Opens the thread started from a message (absent inside a thread). */
  openThread?: (thread: ThreadRef) => void;
}

/** The message being edited in place, and its text so far. */
export interface Editing {
  message: TextMessage;
  draft: string;
  setDraft(text: string): void;
  save(): void;
  cancel(): void;
}

/** Within this many pixels of an end, the next page there loads. */
const EDGE_PX = 600;
/** Within this many pixels of the bottom counts as at the bottom. */
const BOTTOM_PX = 48;
const FLASH_MS = 1_600;

/**
 * A channel's or thread's text: a window of its history (community.md
 * section 9), newest at the bottom and kept there while the reader is at the
 * bottom of the present. Scrolling up loads older pages and holds the place;
 * scrolling down loads newer ones when the window isn't at the present. A
 * "New messages" line marks what came since it was last read, and bars offer
 * to mark it read or jump back to the present. Files dropped on it are
 * attached to the next message.
 */
export function ChannelMessages({ voice, state, channelId, name, editing, reactingId, actions, onDropFiles }: {
  voice: VoiceClient;
  state: VoiceState;
  channelId: string;
  /** For the list's name: "<name> text chat". */
  name: string;
  editing: Editing | null;
  reactingId: number | undefined;
  actions: LineActions;
  onDropFiles: (files: FileList) => void;
}) {
  const text = state.text[channelId];
  const messages = text?.messages ?? [];
  const count = messages.length;
  const me = state.me?.id;
  const [dropping, setDropping] = useState(false);
  const [flash, setFlash] = useState<number | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  /** Whether the reader is at the bottom of the present, so new content keeps them there. */
  const pinned = useRef(true);
  const handledAnchor = useRef(0);
  const resolve = useMentionResolver(state);
  const self: MentionSelf | undefined = state.me ? { id: state.me.id, roleIds: state.me.roles ?? [] } : undefined;

  // Before the list changes: the top message on screen and where it sits, so
  // a page joining either end (or the far end dropping) doesn't move the reader.
  const lastMessages = useRef(messages);
  const place = useRef<{ id: number; top: number } | null>(null);
  if (lastMessages.current !== messages) {
    lastMessages.current = messages;
    place.current = topOnScreen(scroller.current);
  }

  // Opening this channel's chat again (it unmounts while direct messages are
  // on screen): back where the reader left it, at the newest message or on
  // the one they were reading. The anchor it had already followed then is
  // not followed again; one asked for while away (a jump) still is.
  // (ChannelPane is keyed by channel, so this runs once per channel shown.)
  const restored = useRef(false);
  if (!restored.current) {
    restored.current = true;
    const saved = scrollPlaces.get(`voice:${channelId}`);
    if (saved) {
      handledAnchor.current = saved.seq ?? 0;
      pinned.current = saved.pinned;
      place.current = !saved.pinned && saved.id !== null ? { id: saved.id, top: saved.top } : null;
    }
  }
  // Unmount hooks run while the list is still on the page, so it can be measured.
  useLayoutEffect(() => {
    const list = scroller.current;
    return () => {
      if (!list) return;
      const top = pinned.current ? null : topOnScreen(list);
      scrollPlaces.set(`voice:${channelId}`, { pinned: pinned.current, id: top?.id ?? null, top: top?.top ?? 0, seq: handledAnchor.current });
    };
  }, []);

  const atBottom = (list: HTMLElement) => list.scrollHeight - list.scrollTop - list.clientHeight < BOTTOM_PX;

  /** At the bottom of the present with the window focused: what's here has been read. */
  const markIfRead = () => {
    if (pinned.current && document.hasFocus() && text?.loaded && !text.hasAfter) voice.markRead(channelId);
  };

  /** Loads the next page at whichever end the reader is near. */
  const pageIfNear = (list: HTMLElement) => {
    if (!text?.loaded || text.loading) return;
    if (list.scrollTop < EDGE_PX && text.hasMore) {
      voice.loadText(channelId, true).catch((failure) => toastError("Couldn't load earlier messages", failure));
    } else if (list.scrollHeight - list.scrollTop - list.clientHeight < EDGE_PX && text.hasAfter) {
      voice.loadNewer(channelId).catch((failure) => toastError("Couldn't load newer messages", failure));
    }
  };

  // After every change: go where a load asked (the bottom, the New messages
  // line, a message), else stay at the bottom, else hold the reader's place.
  useLayoutEffect(() => {
    const list = scroller.current;
    if (!list || !text?.loaded) return;
    const anchor = text.anchor;
    if (anchor && anchor.seq !== handledAnchor.current) {
      const target = anchor.id !== null ? list.querySelector<HTMLElement>(`[data-message="${anchor.id}"]`) : null;
      if (anchor.to === "bottom" || !target) {
        list.scrollTop = list.scrollHeight;
        pinned.current = !text.hasAfter;
      } else if (anchor.to === "divider") {
        // The line just below the top, with a little of what was read above it.
        list.scrollTop = Math.max(0, target.offsetTop - list.offsetTop - 80);
        pinned.current = atBottom(list) && !text.hasAfter;
      } else {
        target.scrollIntoView({ block: "center" });
        pinned.current = atBottom(list) && !text.hasAfter;
        setFlash(anchor.id);
        window.setTimeout(() => setFlash((current) => (current === anchor.id ? null : current)), FLASH_MS);
      }
      handledAnchor.current = anchor.seq;
      place.current = null;
    } else if (pinned.current && !text.hasAfter) {
      list.scrollTop = list.scrollHeight;
    } else if (place.current) {
      const kept = list.querySelector<HTMLElement>(`[data-message="${place.current.id}"]`);
      if (kept) list.scrollTop += kept.getBoundingClientRect().top - list.getBoundingClientRect().top - place.current.top;
      // A place kept from before switching away, no longer in the loaded window: the newest instead.
      else if (list.scrollTop === 0 && !text.hasAfter) {
        list.scrollTop = list.scrollHeight;
        pinned.current = true;
      }
    }
    place.current = null;
    markIfRead();
  });

  // Pictures and videos decrypt and load after their message shows, and the
  // list shrinks when the attachment tray opens: neither renders this.
  useEffect(() => {
    const list = scroller.current;
    if (!list) return undefined;
    const keep = () => {
      if (pinned.current) list.scrollTop = list.scrollHeight;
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

  // Coming back to the window reads what is on screen.
  useEffect(() => {
    window.addEventListener("focus", markIfRead);
    return () => window.removeEventListener("focus", markIfRead);
  });

  const marker = state.reads[channelId]?.lastReadId ?? 0;
  const divider = text?.divider ?? null;
  const unreadFrom = divider !== null ? firstUnread(messages, divider, me) : null;
  const unread = divider !== null ? unreadCount(messages, divider, me) : 0;
  // The bar goes once the marker has moved past the line (read here or on another device).
  const showReadBar = Boolean(unreadFrom) && marker <= (divider ?? 0);

  function scrollToDivider() {
    const list = scroller.current;
    const target = unreadFrom && list?.querySelector<HTMLElement>(`[data-message="${unreadFrom.id}"]`);
    if (list && target) list.scrollTop = Math.max(0, target.offsetTop - list.offsetTop - 80);
  }

  return (
    <div class="chat-wrap">
      {showReadBar && unreadFrom && (
        <div class="chat__bar chat__bar--unread" role="status">
          <button type="button" class="chat__bar-text" onClick={scrollToDivider}>
            {unread}{text?.hasAfter ? "+" : ""} new {unread === 1 && !text?.hasAfter ? "message" : "messages"} since {clockTime(iso(unreadFrom.createdAt))}
          </button>
          <button type="button" class="chat__bar-action" onClick={() => voice.markAllRead(channelId).catch((failure) => toastError("Couldn't mark as read", failure))}>
            Mark as read<Icon name="done_all" size={16} />
          </button>
        </div>
      )}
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
        aria-label={`${name} text chat`}
        aria-busy={text?.loading ? "true" : undefined}
        onScroll={(event) => {
          const list = event.currentTarget;
          pinned.current = atBottom(list) && !text?.hasAfter;
          pageIfNear(list);
          markIfRead();
        }}
      >
        {text?.loaded && text.hasMore && (
          text.paging === "older"
            ? <p class="chat__paging" role="status"><span class="spinner" aria-hidden="true" />Loading earlier messages…</p>
            : <button type="button" class="button button--ghost button--sm chat__earlier" onClick={() => voice.loadText(channelId, true).catch((failure) => toastError("Couldn't load earlier messages", failure))}>Load earlier messages</button>
        )}
        {(!text?.loaded || (text.loading && text.paging === null)) && <Spinner label="Loading chat" />}
        {text?.loaded && !text.loading && count === 0 && <EmptyState icon="chat_bubble" title="No messages yet" sub={`Text in ${name} stays here for everyone on the server.`} />}
        {text?.loaded && !text.hasMore && count > 0 && <p class="chat__start">This is the start of {name}.</p>}
        {messages.map((message, index) => {
          const previous = messages[index - 1];
          const newDay = !previous || !sameDay(iso(previous.createdAt), iso(message.createdAt));
          const isNew = unreadFrom?.id === message.id;
          const grouped = !newDay && !isNew && !message.replyTo && previous.author.id === message.author.id && message.createdAt - previous.createdAt < 5 * 60_000;
          return (
            <div key={message.id}>
              {newDay && <p class="chat__day overline">{dayLabel(iso(message.createdAt))}</p>}
              {isNew && <div class="chat__new" role="separator" aria-label="New messages"><span>New messages</span></div>}
              <ChannelLine
                voice={voice}
                state={state}
                message={message}
                grouped={grouped}
                editing={editing?.message.id === message.id ? editing : null}
                reacting={reactingId === message.id}
                flash={flash === message.id}
                actions={actions}
                resolve={resolve}
                self={self}
              />
            </div>
          );
        })}
        {text?.paging === "newer" && <p class="chat__paging" role="status"><span class="spinner" aria-hidden="true" />Loading newer messages…</p>}
      </div>
      {text?.loaded && text.hasAfter && (
        <div class="chat__bar chat__bar--older" role="status">
          <span class="chat__bar-text">You're viewing older messages{text.newer > 0 ? ` · ${text.newer} new` : ""}</span>
          <button type="button" class="chat__bar-action" onClick={() => voice.jumpToPresent(channelId).catch((failure) => toastError("Couldn't load the newest messages", failure))}>
            Jump to present<Icon name="arrow_downward" size={16} />
          </button>
        </div>
      )}
    </div>
  );
}

/** "3 messages · last 5 minutes ago" for a thread chip. */
function threadSummary(thread: ThreadRef): string {
  const count = `${thread.count} ${thread.count === 1 ? "message" : "messages"}`;
  return thread.lastAt ? `${count} · last ${relativeTimeInline(iso(thread.lastAt))}` : count;
}

/**
 * One message. It can take keyboard focus, which shows its actions and lets
 * the context-menu key or Shift+F10 open its menu.
 */
function ChannelLine({ voice, state, message, grouped, editing, reacting, flash, actions, resolve, self }: {
  voice: VoiceClient;
  state: VoiceState;
  message: TextMessage;
  grouped: boolean;
  editing: Editing | null;
  reacting: boolean;
  flash: boolean;
  actions: LineActions;
  resolve: MentionResolver;
  self: MentionSelf | undefined;
}) {
  const own = message.author.id === state.me?.id;
  const shown = shownAttachments(message);
  const images = shown.filter((item) => item.kind === "image");
  const media = shown.filter((item) => item.kind !== "image");
  const read = textOf(message.body, message.plain);
  // Mentions count only when the sealed (signed) ones match what the server was told.
  const sealedMentions = message.plain?.status === "ok" && message.plain.verified ? message.plain.mentions : undefined;
  const trusted = sealedMentions && mentionsEqual(sealedMentions, message.mentions) ? sealedMentions : null;
  const mentioned = !own && Boolean(self) && mentionsMe(trusted, self!, true);
  const hasPills = Boolean(read.body) && tokenizeMentions(read.body).some((token) => token.type !== "text");
  // A reply to you stands out, as a mention does in Discord.
  const forMe = !own && !mentioned && message.replyTo?.author.id === state.me?.id && !message.replyTo?.deleted;
  const classes = [
    "line", grouped && "line--grouped", forMe && "is-for-me", mentioned && MENTION_LINE_CLASS, message.pinnedAt && "is-pinned",
    flash && "is-flash", editing && "is-editing", reacting && "is-active",
  ].filter(Boolean).join(" ");
  const pinner = message.pinnedBy ? state.members.find((member) => member.id === message.pinnedBy)?.username : undefined;
  const original = message.replyTo ? state.text[message.channelId]?.messages.find((item) => item.id === message.replyTo!.id) : undefined;
  const replied = message.replyTo ? state.members.find((member) => member.id === message.replyTo!.author.id) : undefined;
  return (
    <div class={classes} data-message={message.id} tabIndex={0} onContextMenu={(event) => actions.menu(event, message)}>
      {message.replyTo && <ReplyPreview reply={message.replyTo} original={original} avatar={original?.author.avatar ?? replied?.avatar ?? null} voice={voice} colour={nameColour(state, message.replyTo.author.id)} onJump={actions.jump} />}
      <div class="line__row">
        {grouped
          ? <span class="line__gutter"><small>{clockTime(iso(message.createdAt))}</small></span>
          : <Avatar name={message.author.username} src={message.author.avatar} size={32} round />}
        <div class="line__body">
          {!grouped && (
            <p class="line__meta">
              <strong style={{ color: nameColour(state, message.author.id) }}>{message.author.username}</strong>
              <small title={new Date(message.createdAt).toLocaleString()}>{clockTime(iso(message.createdAt))}</small>
              {message.pinnedAt && <PinnedMark at={message.pinnedAt} by={pinner} />}
            </p>
          )}
          {grouped && message.pinnedAt && <p class="line__meta line__meta--pin"><PinnedMark at={message.pinnedAt} by={pinner} /></p>}
          {message.deleted && <p class="line__text line__text--gone">{DELETED_TEXT}</p>}
          {!message.deleted && editing && <EditBox editing={editing} limit={state.messageLimit} />}
          {!message.deleted && !editing && (read.state === "waiting" || read.state === "failed") && (
            <p class="line__text line__text--sealed">{sealedText(read)}</p>
          )}
          {!message.deleted && !editing && read.body && (
            <p class="line__text">
              {hasPills
                ? <MentionText body={read.body} resolve={resolve} me={self} mentions={trusted} renderText={(part) => <RichText body={part} emojis={state.emojis} voice={voice} />} />
                : <RichText body={read.body} emojis={state.emojis} voice={voice} />}
              {message.editedAt && <small class="line__edited" title={`Edited ${new Date(message.editedAt).toLocaleString()}`}> (edited)</small>}
            </p>
          )}
          {!message.deleted && read.state === "plain" && (
            <small class="line__flag" title="Sent before this server encrypted messages">Not encrypted</small>
          )}
          {!message.deleted && read.state === "ok" && !read.verified && (
            <small class="line__flag is-warning" title="The author can't be confirmed: this message may be forged by someone else with access to this channel"><Icon name="warning" size={14} />Sender couldn't be verified</small>
          )}
          {!message.deleted && images.length > 0 && <Gallery images={images} voice={voice} onOpen={(index) => actions.openImages(images, index)} />}
          {!message.deleted && media.length > 0 && (
            <div class="line__attachments">
              {media.map((attachment) => <AttachmentView key={attachment.id} attachment={attachment} voice={voice} />)}
            </div>
          )}
          {message.thread && actions.openThread && (
            <button type="button" class="line__thread" aria-label={`Open thread ${message.thread.name}, ${threadSummary(message.thread)}`} onClick={() => actions.openThread!(message.thread!)}>
              <Icon name="forum" size={16} />
              <strong>{message.thread.name}</strong>
              <span>{threadSummary(message.thread)}</span>
              <Icon name="chevron_right" size={16} />
            </button>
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
          state={state}
          onReact={(emoji) => actions.toggleReaction(message, emoji)}
          onPicker={(anchor) => actions.pickReaction(message, anchor)}
          onReply={() => actions.reply(message)}
          onEdit={() => actions.edit(message)}
          onMore={(event) => actions.more(event, message)}
        />
      )}
    </div>
  );
}

function PinnedMark({ at, by }: { at: number; by: string | undefined }) {
  const label = `Pinned${by ? ` by ${by}` : ""} ${new Date(at).toLocaleString()}`;
  return <span class="line__pinned" title={label} aria-label={label} role="img"><Icon name="push_pin" size={14} />Pinned</span>;
}

/** Editing a message where it is: Enter saves, Escape cancels. */
function EditBox({ editing, limit }: { editing: Editing; limit: number }) {
  const field = useRef<HTMLTextAreaElement>(null);
  return (
    <div class="line__edit">
      <textarea
        class="input"
        aria-label="Edit message"
        rows={1}
        maxLength={limit}
        value={editing.draft}
        ref={(box) => {
          field.current = box;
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
      <SpellLayer field={field} />
      <small>
        Escape to <button type="button" class="link" onClick={editing.cancel}>cancel</button>
        {" · "}Enter to <button type="button" class="link" onClick={editing.save}>save</button>
      </small>
    </div>
  );
}
