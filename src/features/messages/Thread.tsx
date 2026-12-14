import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { openSite, profilePath } from "../../app/native";
import { ConfirmDialog, DELETED_REPLY_TEXT, DELETED_TEXT, deleteMessageConfirm, type Confirm } from "../../components/confirm";
import { copyImage, copyText, openFieldMenu, openMenu, saveImage, type MenuEntry } from "../../components/contextMenu";
import { SpellLayer } from "../../components/spellcheck";
import { restorePlace, scrollPlaces, topOnScreen } from "../../components/scrollPlace";
import { clockTime, dayLabel, messageTime, sameDay } from "../../components/time";
import { toast, toastError } from "../../components/toast";
import { useFocusReturn, useLayer, useScrimClose } from "../../components/layers";
import { Avatar, errorMessage, Icon, IconButton, isAbort, Spinner, useDismiss } from "../../components/ui";
import type { Session } from "../../services/api/auth";
import { ApiError } from "../../services/api/client";
import {
  clientMsgId as newClientMsgId,
  deleteMessage,
  editMessage,
  IMAGE_TYPES,
  leaveConversation,
  MAX_IMAGE_BYTES,
  MAX_IMAGES,
  openConversation,
  sendMessage,
  setBlocked,
  setThreadState,
  toggleReaction,
  type Conversation,
  type Media,
  type Message,
  type Participant,
  type Thread,
  type ThreadState,
  uploadImages,
} from "../../services/api/messages";

const POLL_MS = 5_000;
const GROUP_WINDOW_MS = 7 * 60_000;
const MAX_LENGTH = 4000;
const DEFAULT_REACTIONS = ["👍", "🔥", "💀"];
const EMOJIS = ["👍", "🔥", "💀", "😂", "🙌", "🎯", "🧠", "😤", "😅", "🥶", "👀", "🫡", "💪", "🏆", "⚡", "🎮"];
// The server's mention pattern (services/dm/dmMentionService.js).
const MENTION = /(^|[^A-Za-z0-9_@-])@([A-Za-z0-9_-]{2,20})(?![A-Za-z0-9_-])/g;

interface Props {
  session: Session;
  id: string;
  /** The list row, for the header while the thread loads. */
  summary?: Conversation;
  /** Unread messages when the conversation was opened, for the "New messages" line. */
  unread: number;
  draft: string;
  onDraft: (text: string) => void;
  detailsOpen: boolean;
  onToggleDetails: () => void;
  /** Something the conversation list shows has changed. */
  onChanged: () => void;
  /** The viewer is no longer in this conversation. */
  onGone: () => void;
  onAddPeople: (thread: Thread) => void;
}

/** A photo picked for the next message, with a local preview address. */
interface PendingPhoto {
  key: string;
  file: File;
  url: string;
}

const photoName = (src: string, type: string) => `invid-photo-${src.slice(-8).replace(/[^a-z0-9]/gi, "")}.${type.split("/")[1] || "jpg"}`;

async function photoBlob(src: string): Promise<Blob> {
  return (await fetch(src)).blob();
}

/** Open, Copy and Save for a photo that has loaded. */
function photoEntries(src: string, onOpen: (src: string) => void): MenuEntry[] {
  return [
    { icon: "open_in_full", label: "Open photo", run: () => onOpen(src) },
    {
      icon: "content_copy",
      label: "Copy photo",
      run: () => void photoBlob(src).then(copyImage).then(() => toast("Photo copied"), (failure) => toastError("Couldn't copy the photo", failure)),
    },
    {
      icon: "download",
      label: "Save photo",
      run: () => void photoBlob(src).then((blob) => saveImage(blob, photoName(src, blob.type)), (failure) => toastError("Couldn't save the photo", failure)),
    },
  ];
}

interface Banner {
  mode: "reply" | "edit";
  message: Message;
}

function merge(previous: Message[], page: Message[]): Message[] {
  const sending = previous.filter((message) => message.sending);
  if (!page.length) return sending;
  const landed = new Set(page.map((message) => message.clientMsgId).filter(Boolean));
  return [
    ...previous.filter((message) => !message.sending && message.id < page[0].id),
    ...page,
    ...sending.filter((message) => !landed.has(message.clientMsgId)),
  ];
}

const presenceLabel = (person?: Participant) =>
  person?.presence === "online" ? "Online" : person?.presence === "idle" ? "Idle" : person?.lastSeen || "Offline";

export function ThreadView(props: Props) {
  const { session, id, summary, onChanged } = props;
  const me = session.user.id;
  const [thread, setThread] = useState<Thread | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [error, setError] = useState("");
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [banner, setBanner] = useState<Banner | null>(null);
  const [menu, setMenu] = useState(false);
  const [picker, setPicker] = useState(false);
  const [find, setFind] = useState("");
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [unreadFrom, setUnreadFrom] = useState<number | null>(null);
  const [photos, setPhotosState] = useState<PendingPhoto[]>([]);
  const [dragging, setDragging] = useState(false);
  const [viewer, setViewer] = useState<string | null>(null);
  const photosRef = useRef<PendingPhoto[]>([]);
  const filePicker = useRef<HTMLInputElement>(null);
  // Previews shown in messages still sending; released when the thread closes.
  const localUrls = useRef<string[]>([]);
  const scroller = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const view = useRef(new AbortController());
  const loading = useRef(false);
  const newest = useRef(0);
  const stick = useRef(true);
  const anchor = useRef<number | null>(null);
  /**
   * Where this conversation was left when the view last switched away (to a
   * voice server, say): restored once its messages are back. Null when the
   * reader was at the newest message, which is where a thread opens anyway.
   */
  const leftAt = useRef(((saved) => (saved && !saved.pinned && saved.id !== null ? { id: saved.id, top: saved.top } : null))(scrollPlaces.get(`dm:${id}`)));
  /** The draft put aside while a message is edited in the box; null when not editing. */
  const keptDraft = useRef<string | null>(null);
  const menuRoot = useRef<HTMLDivElement>(null);
  const pickerBox = useRef<HTMLDivElement>(null);
  const pickerToggle = useRef<HTMLSpanElement>(null);
  useDismiss(menu, () => setMenu(false), menuRoot);
  useDismiss(picker, () => setPicker(false), pickerBox, pickerToggle);

  async function refresh(initial = false) {
    if (loading.current) return;
    loading.current = true;
    try {
      const data = await openConversation(session, id, view.current.signal, { markRead: initial || document.hasFocus() });
      const latest = data.messages.at(-1)?.id ?? 0;
      if (initial) {
        setHasMore(data.hasMore);
        if (props.unread) {
          const read = data.previousReadMessageId ?? 0;
          setUnreadFrom(data.messages.find((message) => message.id > read && message.senderId !== me && message.type !== "system")?.id ?? null);
        }
      }
      setThread(data);
      setMessages((previous) => merge(previous, data.messages));
      setError("");
      if (initial || latest !== newest.current) onChanged();
      newest.current = latest;
    } catch (failure) {
      if (isAbort(failure) || view.current.signal.aborted) return;
      if (failure instanceof ApiError && (failure.status === 403 || failure.status === 404) && !initial) return props.onGone();
      if (initial) setError(errorMessage(failure));
    } finally {
      loading.current = false;
    }
  }

  useEffect(() => {
    view.current = new AbortController();
    void refresh(true);
    const timer = setInterval(() => {
      if (!document.hidden) void refresh();
    }, POLL_MS);
    return () => {
      clearInterval(timer);
      view.current.abort();
    };
  }, [id]);

  useEffect(() => () => {
    for (const photo of photosRef.current) URL.revokeObjectURL(photo.url);
    for (const url of localUrls.current) URL.revokeObjectURL(url);
  }, []);

  useEffect(() => {
    const field = input.current;
    if (!field || !thread) return;
    field.value = props.draft;
    resize();
    field.focus();
  }, [thread === null]);

  // Keep the newest message in view unless the reader has scrolled up, and
  // hold their place when an earlier page is added above it.
  useLayoutEffect(() => {
    const box = scroller.current;
    if (!box) return;
    if (leftAt.current && messages.length) {
      // Back on the message being read, if the first page still holds it.
      const back = restorePlace(box, leftAt.current.id, leftAt.current.top);
      stick.current = !back;
      leftAt.current = null;
      if (back) return;
    }
    if (anchor.current !== null) {
      box.scrollTop += box.scrollHeight - anchor.current;
      anchor.current = null;
    } else if (stick.current) {
      box.scrollTop = box.scrollHeight;
    }
  }, [messages, find]);

  // Photos load after their message shows, and the list shrinks when the
  // photo tray opens: neither changes `messages`. At the bottom, stay there.
  useEffect(() => {
    const box = scroller.current;
    if (!box) return undefined;
    const keep = () => {
      if (stick.current) box.scrollTop = box.scrollHeight;
    };
    box.addEventListener("load", keep, true);
    const observer = new ResizeObserver(keep);
    observer.observe(box);
    return () => {
      box.removeEventListener("load", keep, true);
      observer.disconnect();
    };
  }, []);

  // Unmount hooks run while the list is still on the page, so it can be measured.
  useLayoutEffect(() => () => {
    const box = scroller.current;
    if (!box) return;
    const top = stick.current ? null : topOnScreen(box);
    scrollPlaces.set(`dm:${id}`, { pinned: stick.current || !top, id: top?.id ?? null, top: top?.top ?? 0 });
  }, []);

  function onScroll() {
    const box = scroller.current!;
    stick.current = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
  }

  async function loadOlder() {
    const first = messages.find((message) => !message.sending);
    if (!first || loadingOlder) return;
    setLoadingOlder(true);
    try {
      const page = await openConversation(session, id, view.current.signal, { before: first.id });
      anchor.current = scroller.current!.scrollHeight;
      setMessages((previous) => [...page.messages, ...previous]);
      setHasMore(page.hasMore && page.messages.length > 0);
    } catch (failure) {
      if (!isAbort(failure)) toastError("Couldn't load earlier messages", failure);
    } finally {
      setLoadingOlder(false);
    }
  }

  function resize() {
    const field = input.current;
    if (!field) return;
    field.style.height = "auto";
    field.style.height = `${Math.min(field.scrollHeight, 150)}px`;
  }

  /** Puts text in the message box without touching the saved draft. */
  function fill(text: string) {
    if (!input.current) return;
    input.current.value = text;
    resize();
    input.current.focus();
  }

  /** Changes the box's text, and the conversation's draft unless a message is being edited. */
  function setText(text: string) {
    fill(text);
    saveDraft(text);
  }

  function saveDraft(text: string) {
    if (keptDraft.current === null) props.onDraft(text);
  }

  /** Leaves editing: the draft that was put aside comes back. */
  function endEdit() {
    const draft = keptDraft.current;
    keptDraft.current = null;
    if (draft !== null) fill(draft);
  }

  const patch = (messageId: number, change: Partial<Message>) =>
    setMessages((rows) => rows.map((row) => (row.id === messageId ? { ...row, ...change } : row)));

  function setPhotos(next: PendingPhoto[]) {
    photosRef.current = next;
    setPhotosState(next);
  }

  /** Adds photos to the next message, within the server's types and limits. */
  function addPhotos(files: File[]) {
    if (!files.length || thread?.blockedEither) return;
    const images = files.filter((file) => IMAGE_TYPES.includes(file.type));
    const fitting = images.filter((file) => file.size <= MAX_IMAGE_BYTES);
    const room = MAX_IMAGES - photosRef.current.length;
    if (images.length < files.length) toast("Only photos can be attached", "Use JPG, PNG, WebP or GIF.", true);
    else if (fitting.length < images.length) toast("That photo is too large", "Photos can be up to 10 MB each.", true);
    else if (fitting.length > room) toast(`You can send up to ${MAX_IMAGES} photos at once`, "", true);
    const added = fitting.slice(0, Math.max(0, room)).map((file) => ({ key: newClientMsgId(), file, url: URL.createObjectURL(file) }));
    if (!added.length) return;
    setPhotos([...photosRef.current, ...added]);
    input.current?.focus();
  }

  function removePhoto(key: string) {
    const photo = photosRef.current.find((item) => item.key === key);
    if (photo) URL.revokeObjectURL(photo.url);
    setPhotos(photosRef.current.filter((item) => item.key !== key));
    input.current?.focus();
  }

  async function send() {
    const text = input.current!.value.trim();
    const current = banner;
    if (current?.mode === "edit") {
      setBanner(null);
      endEdit();
      // Emptied, a message with nothing else in it is deleted instead, as voice chat does.
      if (!text) {
        if (!current.message.media?.length) remove(current.message, false);
        return;
      }
      if (text === current.message.message) return;
      try {
        const result = await editMessage(session, id, current.message.id, text);
        patch(current.message.id, { message: result.message, editedAt: result.editedAt });
        onChanged();
      } catch (failure) {
        toastError("Couldn't edit the message", failure);
        keptDraft.current = input.current?.value ?? "";
        setBanner(current);
        fill(text);
      }
      return;
    }

    const attached = photosRef.current;
    if (!text && !attached.length) return;
    setBanner(null);
    setText("");
    setPhotos([]);

    const reply = current?.message;
    const clientMsgId = newClientMsgId();
    const preview: Media[] = attached.map((photo) => ({ url: photo.url, attachmentId: null, type: "image" }));
    stick.current = true;
    setMessages((rows) => [...rows, {
      id: Number.MAX_SAFE_INTEGER,
      clientMsgId,
      message: text,
      media: preview,
      senderId: me,
      senderUsername: session.user.username,
      createdAt: new Date().toISOString(),
      type: "user",
      sending: true,
      replyTo: reply ? { id: reply.id, senderUsername: reply.senderUsername, preview: reply.message } : null,
    }]);
    try {
      const mediaUrls = attached.length ? await uploadImages(session, attached.map((photo) => photo.file)) : [];
      const saved = await sendMessage(session, id, text, { replyToMessageId: reply?.id, mediaUrls, id: clientMsgId }).sent;
      localUrls.current.push(...attached.map((photo) => photo.url));
      setMessages((rows) => rows.some((row) => !row.sending && row.clientMsgId === clientMsgId)
        ? rows.filter((row) => !(row.sending && row.clientMsgId === clientMsgId))
        : rows.map((row) => (row.clientMsgId === clientMsgId
          ? { ...saved, media: saved.media?.length ? saved.media : preview, clientMsgId, type: "user" }
          : row)));
      newest.current = Math.max(newest.current, saved.id);
      setUnreadFrom(null);
      onChanged();
    } catch (failure) {
      setMessages((rows) => rows.filter((row) => row.clientMsgId !== clientMsgId));
      toastError(attached.length ? "Photos not sent" : "Message not sent", failure);
      if (current) setBanner(current);
      if (!input.current?.value) setText(text);
      if (!photosRef.current.length) setPhotos(attached);
      else attached.forEach((photo) => URL.revokeObjectURL(photo.url));
    }
  }

  function onKey(event: KeyboardEvent) {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      void send();
    } else if (event.key === "Escape" && banner) {
      cancelBanner();
    }
  }

  function cancelBanner() {
    if (banner?.mode === "edit") endEdit();
    setBanner(null);
  }

  function insertEmoji(emoji: string) {
    const field = input.current!;
    field.setRangeText(emoji, field.selectionStart, field.selectionEnd, "end");
    saveDraft(field.value);
    field.focus();
  }

  async function react(message: Message, emoji: string) {
    try {
      const result = await toggleReaction(session, id, message.id, emoji);
      patch(message.id, { reactions: result.reactions });
    } catch (failure) {
      toastError("Couldn't add the reaction", failure);
    }
  }

  async function setState(action: ThreadState, change: Partial<Thread>, done?: [string, string]) {
    setMenu(false);
    try {
      await setThreadState(session, id, action);
      setThread((current) => current && { ...current, ...change });
      onChanged();
      if (done) toast(...done);
    } catch (failure) {
      toastError("Couldn't update the conversation", failure);
    }
  }

  const title = thread?.conversationName ?? summary?.conversationName ?? "Conversation";
  const group = (thread?.conversationType ?? summary?.conversationType) === "group";
  const participants = thread?.participants ?? [];
  const others = participants.filter((person) => !person.isCurrentUser);
  const other = group ? undefined : others[0];
  const names = useMemo(() => new Map(participants.map((person) => [person.username.toLowerCase(), person])), [thread]);
  const myName = session.user.username.toLowerCase();

  const needle = find.trim().toLowerCase();
  const shown = needle
    ? messages.filter((message) => message.type !== "system" && !message.deleted && message.message.toLowerCase().includes(needle))
    : messages;

  const last = messages.at(-1);
  let seen = "";
  if (thread && last && !last.sending && last.senderId === me && !needle) {
    const count = others.filter((person) => (thread.readCursors[String(person.id)] ?? 0) >= last.id).length;
    if (count) seen = group ? `Seen by ${count} of ${others.length}` : "Seen";
  }

  const pin = () => setState(thread!.isPinned ? "unpin" : "pin", { isPinned: !thread!.isPinned });
  const mute = () => setState(thread!.isMuted ? "unmute" : "mute", { isMuted: !thread!.isMuted });
  const archive = () => thread!.isArchived
    ? setState("unarchive", { isArchived: false }, ["Moved to inbox", ""])
    : setState("archive", { isArchived: true }, ["Conversation archived", "It comes back when someone replies."]);
  const block = () => {
    setMenu(false);
    if (!other) return;
    if (thread!.blockedByMe) {
      setBlocked(session, other.id, false).then(() => refresh(), (failure) => toastError("Unblock failed", failure));
    } else {
      setConfirm({
        title: `Block ${other.username}?`,
        body: "They won't be able to message you.",
        label: "Block",
        run: () => setBlocked(session, other.id, true).then(() => refresh()),
      });
    }
  };
  const leave = () => {
    setMenu(false);
    setConfirm({
      title: "Leave this conversation?",
      body: "You will stop receiving messages from this group.",
      label: "Leave",
      run: () => leaveConversation(session, id).then(props.onGone),
    });
  };
  /** Deletes a message after asking, or straight away with Shift held, as voice chat does. */
  function remove(message: Message, skipConfirm: boolean) {
    const run = () => deleteMessage(session, id, message.id).then(() => {
      patch(message.id, { deleted: true, message: DELETED_TEXT, media: [], reactions: {} });
      onChanged();
    });
    if (skipConfirm) run().catch((failure) => toastError("Couldn't delete the message", failure));
    else setConfirm(deleteMessageConfirm(run));
  }
  const reactionSet = thread?.capabilities?.reactionSet ?? DEFAULT_REACTIONS;
  const startReply = (message: Message) => {
    if (banner?.mode === "edit") endEdit();
    setBanner({ mode: "reply", message });
    input.current?.focus();
  };
  /** Edits in the message box. Whatever was typed there is put aside and comes back after. */
  const startEdit = (message: Message) => {
    if (!message.message) return;
    if (keptDraft.current === null) keptDraft.current = input.current?.value ?? "";
    setBanner({ mode: "edit", message });
    fill(message.message);
  };

  /** The message's right-click menu, and the hover toolbar's More button. */
  function messageMenu(event: MouseEvent, message: Message) {
    if (message.sending) return event.preventDefault();
    const photo = (event.target as Element).closest?.("img.photo") as HTMLImageElement | null;
    const selection = window.getSelection()?.toString().trim() ?? "";
    const user = message.type !== "system";
    const live = user && !message.deleted;
    const canAct = live && !thread?.blockedEither;
    const mine = message.senderId === me;
    openMenu(event, [
      canAct && { reactions: reactionSet, onPick: (emoji) => void react(message, emoji) },
      ...(photo?.src ? [...photoEntries(photo.src, setViewer), "rule" as const] : []),
      canAct && { icon: "reply", label: "Reply", run: () => startReply(message) },
      canAct && mine && Boolean(message.message) && { icon: "edit", label: "Edit message", run: () => startEdit(message) },
      selection
        ? { icon: "content_copy", label: "Copy", hint: "Ctrl+C", run: () => void copyText(selection) }
        : Boolean(message.message) && !message.deleted && { icon: "content_copy", label: "Copy text", run: () => void copyText(message.message) },
      live && !mine && message.senderId !== null && { icon: "person", label: "View profile", run: () => openSite(profilePath(message.senderId!)) },
      "rule",
      canAct && mine && { icon: "delete", label: "Delete message", danger: true, run: (click) => remove(message, click.shiftKey) },
    ]);
  }

  const exit = group
    ? { icon: "logout", label: "Leave conversation", run: leave }
    : { icon: "block", label: thread?.blockedByMe ? `Unblock ${other?.username ?? ""}` : `Block ${other?.username ?? ""}`, run: block };

  function body(text: string): ComponentChildren {
    if (!group || !text.includes("@")) return text;
    const parts: ComponentChildren[] = [];
    let at = 0;
    for (const match of text.matchAll(MENTION)) {
      if (!names.has(match[2].toLowerCase())) continue;
      const start = match.index + match[1].length;
      parts.push(text.slice(at, start), <span class="mention">@{match[2]}</span>);
      at = start + match[2].length + 1;
    }
    parts.push(text.slice(at));
    return parts;
  }

  const mentionsMe = (message: Message) =>
    group && message.senderId !== me && !message.deleted &&
    [...message.message.matchAll(MENTION)].some((match) => match[2].toLowerCase() === myName);

  return (
    <section class="thread" aria-label="Conversation">
      <header class="thread__head">
        <Avatar
          name={other?.username ?? title}
          src={other?.avatar ?? (group ? null : summary?.primaryParticipant?.avatar)}
          size={32}
          icon={group ? "group" : undefined}
          presence={group ? null : other?.presence ?? summary?.presence ?? "offline"}
        />
        <span class="thread__title">
          <strong>{title}</strong>
          <small>{!thread ? "" : group ? `${participants.length} members` : presenceLabel(other)}</small>
        </span>
        <div class="thread__tools">
          <label class="thread__find">
            <Icon name="search" size={17} />
            <input
              type="search"
              placeholder="Search this chat"
              aria-label="Search in conversation"
              value={find}
              onInput={(event) => setFind(event.currentTarget.value)}
            />
            {needle && <span>{shown.length} {shown.length === 1 ? "match" : "matches"}</span>}
          </label>
          <IconButton icon="info" label="Conversation details" active={props.detailsOpen} onClick={props.onToggleDetails} />
          <div class="popover-anchor" ref={menuRoot}>
            <IconButton icon="more_horiz" label="More conversation actions" outlined expanded={menu} onClick={() => thread && setMenu(!menu)} />
            {menu && thread && (
              <div class="popover menu thread__menu" role="menu">
                <MenuItem icon="push_pin" label={thread.isPinned ? "Unpin" : "Pin"} onClick={pin} />
                <MenuItem icon={thread.isMuted ? "notifications" : "notifications_off"} label={thread.isMuted ? "Unmute" : "Mute"} onClick={mute} />
                <MenuItem icon="inventory_2" label={thread.isArchived ? "Move to inbox" : "Archive"} onClick={archive} />
                {group && thread.isOwner && (
                  <MenuItem icon="person_add" label="Add people" onClick={() => { setMenu(false); props.onAddPeople(thread); }} />
                )}
                {!props.detailsOpen && (
                  <MenuItem icon="group" label="Members and media" onClick={() => { setMenu(false); props.onToggleDetails(); }} />
                )}
                {!thread.accountDeleted && (
                  <>
                    <span class="menu__rule" />
                    <MenuItem icon={exit.icon} label={exit.label} danger onClick={exit.run} />
                  </>
                )}
              </div>
            )}
          </div>
        </div>
      </header>

      <div class="thread__main">
        <div
          class={`thread__column${dragging ? " is-dropping" : ""}`}
          onDragOver={(event) => {
            if (!thread || thread.blockedEither || !event.dataTransfer?.types.includes("Files")) return;
            event.preventDefault();
            event.dataTransfer.dropEffect = "copy";
            setDragging(true);
          }}
          onDragLeave={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false);
          }}
          onDrop={(event) => {
            if (!event.dataTransfer?.files.length) return;
            event.preventDefault();
            setDragging(false);
            addPhotos([...event.dataTransfer.files]);
          }}
        >
          {dragging && (
            <div class="thread__drop" aria-hidden="true">
              <Icon name="add_photo_alternate" size={40} />
              <strong>Drop photos to send</strong>
              <small>Up to {MAX_IMAGES} JPG, PNG, WebP or GIF, 10 MB each</small>
            </div>
          )}
          <div class="thread__scroll" ref={scroller} onScroll={onScroll}>
            {error && (
              <div class="thread__state">
                <p>{error}</p>
                <button type="button" class="button" onClick={() => { setError(""); void refresh(true); }}>Try again</button>
              </div>
            )}
            {!thread && !error && <div class="thread__state"><Spinner label="Loading conversation" /></div>}
            {thread && (
              <>
                {hasMore && !needle ? (
                  <div class="thread__older">
                    <button type="button" class="button" disabled={loadingOlder} onClick={loadOlder}>
                      {loadingOlder ? "Loading…" : "Load earlier messages"}
                    </button>
                  </div>
                ) : !needle && (
                  <div class="thread__intro">
                    <Avatar name={title} size={48} icon={group ? "group" : "person"} />
                    <h3>{title}</h3>
                    <p>
                      {group
                        ? "This is the start of the group conversation."
                        : `This is the start of your conversation with ${title}.`}
                    </p>
                  </div>
                )}
                {needle && shown.length === 0 && <div class="thread__state"><p>No messages match "{find.trim()}".</p></div>}
                {shown.map((message, index) => {
                  const previous = shown[index - 1];
                  const newDay = !previous || !sameDay(previous.createdAt, message.createdAt);
                  const firstUnread = message.id === unreadFrom && !needle;
                  const head = Boolean(needle) || newDay || firstUnread || !previous || previous.type === "system" ||
                    previous.senderId !== message.senderId || Boolean(message.replyTo) ||
                    Date.parse(message.createdAt) - Date.parse(previous.createdAt) > GROUP_WINDOW_MS;
                  const mine = message.senderId === me;
                  const author = message.senderUsername ?? "Deleted User";
                  const reactions = Object.entries(message.reactions ?? {});
                  const usable = !message.deleted && !message.sending;
                  return (
                    <div key={message.sending ? message.clientMsgId : message.id} data-message={message.sending ? undefined : message.id}>
                      {newDay && <div class="divider overline"><span />{dayLabel(message.createdAt)}<span /></div>}
                      {firstUnread && <div class="divider divider--new overline"><span />New messages<span /></div>}
                      {message.type === "system" ? (
                        <div class="system-message" onContextMenu={(event) => messageMenu(event, message)}><Icon name="info" size={15} />{message.message}</div>
                      ) : (
                        <div
                          class={`message${head ? " message--head" : ""}${mentionsMe(message) ? " message--mention" : ""}${message.sending ? " is-sending" : ""}`}
                          tabIndex={0}
                          onContextMenu={(event) => messageMenu(event, message)}
                        >
                          {head
                            ? <Avatar name={author} src={message.senderAvatar} size={36} round />
                            : <span class="message__time">{clockTime(message.createdAt)}</span>}
                          <div class="message__content">
                            {message.replyTo && (
                              <span class="message__reply">
                                <Icon name="reply" size={15} />
                                <strong>{message.replyTo.senderUsername ?? "Deleted User"}</strong>
                                <span>{message.replyTo.deleted ? DELETED_REPLY_TEXT : message.replyTo.preview || "Attachment"}</span>
                              </span>
                            )}
                            {head && (
                              <div class="message__meta">
                                <strong class={mine ? "is-me" : ""}>{author}</strong>
                                <small>{message.sending ? "Sending…" : messageTime(message.createdAt)}</small>
                              </div>
                            )}
                            {(message.message || message.deleted) && (
                              <p class={`message__text${message.deleted ? " is-deleted" : ""}`}>
                                {message.deleted ? DELETED_TEXT : body(message.message)}
                                {message.editedAt && !message.deleted && <small> (edited)</small>}
                              </p>
                            )}
                            {!message.deleted && <Attachments session={session} message={message} onOpen={setViewer} />}
                            {reactions.length > 0 && (
                              <div class="message__reactions">
                                {reactions.map(([emoji, reaction]) => {
                                  const reacted = reaction.userIds.map(Number).includes(me);
                                  return (
                                    <button
                                      type="button"
                                      key={emoji}
                                      class={`reaction${reacted ? " is-mine" : ""}`}
                                      aria-pressed={reacted}
                                      aria-label={`${emoji}, ${reaction.count} ${reaction.count === 1 ? "reaction" : "reactions"}`}
                                      onClick={() => react(message, emoji)}
                                    >
                                      {emoji}<span>{reaction.count}</span>
                                    </button>
                                  );
                                })}
                              </div>
                            )}
                          </div>
                          {usable && !thread.blockedEither && (
                            <div class="message__actions" role="toolbar" aria-label="Message actions">
                              {reactionSet.map((emoji) => (
                                <button type="button" key={emoji} class="message__emoji" aria-label={`React ${emoji}`} onClick={() => react(message, emoji)}>
                                  {emoji}
                                </button>
                              ))}
                              <span class="message__actions-rule" />
                              <IconButton icon="reply" label="Reply" iconSize={18} onClick={() => startReply(message)} />
                              {mine && Boolean(message.message) && (
                                <IconButton icon="edit" label="Edit" iconSize={18} onClick={() => startEdit(message)} />
                              )}
                              {mine && (
                                <button type="button" class="icon-button icon-button--sm" aria-label="Delete" title="Delete (hold Shift to skip the question)" onClick={(event) => remove(message, event.shiftKey)}>
                                  <Icon name="delete" size={18} />
                                </button>
                              )}
                              <IconButton icon="more_horiz" label="More" iconSize={18} onClick={(event) => messageMenu(event, message)} />
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
                {seen && <div class="thread__seen"><Icon name="done_all" size={14} />{seen}</div>}
              </>
            )}
          </div>

          {thread && (
            <div class="composer">
              {thread.blockedEither ? (
                <p class="composer__blocked">
                  <Icon name="block" size={18} />
                  {thread.accountDeleted
                    ? "This account was deleted. You can't send new messages here."
                    : thread.blockedByMe
                      ? "You blocked this member. Unblock them to send a message."
                      : "You can't send messages in this conversation."}
                </p>
              ) : (
                <>
                  <div class="composer__box">
                    {banner && (
                      <div class="composer__banner">
                        <Icon name={banner.mode} size={16} />
                        <span>
                          {banner.mode === "edit" ? "Editing message" : <>Replying to <strong>{banner.message.senderUsername ?? "Deleted User"}</strong></>}
                        </span>
                        <span class="composer__banner-text">{banner.message.message}</span>
                        <IconButton icon="close" label="Cancel" iconSize={16} onClick={cancelBanner} />
                      </div>
                    )}
                    {photos.length > 0 && banner?.mode !== "edit" && (
                      <div class="composer__files" role="list" aria-label="Photos to send">
                        {photos.map((photo) => (
                          <div class="composer__file" role="listitem" key={photo.key}>
                            <img src={photo.url} alt={photo.file.name} />
                            <button type="button" class="composer__file-remove" aria-label={`Remove ${photo.file.name}`} title="Remove" onClick={() => removePhoto(photo.key)}>
                              <Icon name="close" size={14} />
                            </button>
                          </div>
                        ))}
                        {photos.length < MAX_IMAGES && (
                          <button type="button" class="composer__file-add" aria-label="Add another photo" title="Add another photo" onClick={() => filePicker.current?.click()}>
                            <Icon name="add" size={22} />
                          </button>
                        )}
                      </div>
                    )}
                    <div class="composer__row">
                      {banner?.mode !== "edit" && (
                        <IconButton icon="add_photo_alternate" label="Attach photos" size="md" onClick={() => filePicker.current?.click()} />
                      )}
                      <input
                        ref={filePicker}
                        type="file"
                        accept={IMAGE_TYPES.join(",")}
                        multiple
                        hidden
                        onChange={(event) => {
                          addPhotos([...(event.currentTarget.files ?? [])]);
                          event.currentTarget.value = "";
                        }}
                      />
                      <textarea
                        ref={input}
                        rows={1}
                        maxLength={MAX_LENGTH}
                        placeholder={`Message ${group ? "the group" : title}`}
                        aria-label="Message"
                        onInput={(event) => { saveDraft(event.currentTarget.value); resize(); }}
                        onKeyDown={onKey}
                        onPaste={(event) => {
                          const files = [...(event.clipboardData?.files ?? [])];
                          if (!files.some((file) => file.type.startsWith("image/"))) return;
                          event.preventDefault();
                          addPhotos(files);
                        }}
                        onContextMenu={(event) => openFieldMenu(event, event.currentTarget, addPhotos)}
                      />
                      <SpellLayer field={input} />
                      <span class="popover-toggle" ref={pickerToggle}>
                        <IconButton icon="mood" label="Emoji" size="md" active={picker} onClick={() => setPicker(!picker)} />
                      </span>
                      <IconButton icon="send" label="Send" size="md" onClick={send} />
                    </div>
                    {picker && (
                      <div class="composer__emojis" ref={pickerBox}>
                        {EMOJIS.map((emoji) => (
                          <button type="button" key={emoji} onClick={() => insertEmoji(emoji)}>{emoji}</button>
                        ))}
                      </div>
                    )}
                  </div>
                </>
              )}
            </div>
          )}
        </div>

        {props.detailsOpen && thread && (
          <Details
            session={session}
            thread={thread}
            onOpen={setViewer}
            photos={messages.flatMap((message) => (message.deleted ? [] : message.media ?? []).filter((media) => media.type === "image"))}
            onClose={props.onToggleDetails}
            actions={[
              { icon: thread.isMuted ? "notifications" : "notifications_off", label: thread.isMuted ? "Unmute" : "Mute", run: mute },
              { icon: "push_pin", label: thread.isPinned ? "Unpin" : "Pin", run: pin },
              ...(thread.accountDeleted ? [] : [{ ...exit, danger: true }]),
            ]}
          />
        )}
      </div>

      {confirm && (
        <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />
      )}
      {viewer && <PhotoViewer src={viewer} onOpen={setViewer} onClose={() => setViewer(null)} />}
    </section>
  );
}

/** A photo at full size over the conversation. */
function PhotoViewer({ src, onOpen, onClose }: { src: string; onOpen: (src: string) => void; onClose: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  useLayer(true, onClose);
  useFocusReturn(box, (root) => root.querySelector("button"));
  const scrim = useScrimClose(onClose);
  return (
    <div ref={box} class="lightbox" role="dialog" aria-modal="true" aria-label="Photo" {...scrim}>
      <img src={src} alt="Shared photo" onContextMenu={(event) => openMenu(event, photoEntries(src, onOpen).slice(1))} />
      <IconButton icon="close" label="Close photo" size="md" onClick={onClose} />
    </div>
  );
}

function MenuItem({ icon, label, danger, onClick }: { icon: string; label: string; danger?: boolean; onClick: () => void }) {
  return (
    <button type="button" role="menuitem" class={`menu__item${danger ? " is-danger" : ""}`} onClick={onClick}>
      <Icon name={icon} size={18} />{label}
    </button>
  );
}

function Photo({ session, media, onOpen }: { session: Session; media: Media; onOpen: (src: string) => void }) {
  const local = media.url.startsWith("blob:");
  const [src, setSrc] = useState(local ? media.url : "");
  const [failed, setFailed] = useState(false);
  // A signed address changes on every load; the attachment behind it does not.
  const identity = media.attachmentId ?? media.url;
  useEffect(() => {
    // A photo being sent shows its local preview.
    if (local) return setSrc(media.url);
    const view = new AbortController();
    let address = "";
    session.media(media.url, view.signal).then((blob) => {
      address = URL.createObjectURL(blob);
      setSrc(address);
    }, () => setFailed(!view.signal.aborted));
    return () => {
      view.abort();
      if (address) URL.revokeObjectURL(address);
    };
  }, [identity]);
  if (failed) return <span class="attachment"><Icon name="image" size={18} />Photo unavailable</span>;
  return src
    ? <img class="photo" src={src} alt="Shared photo" onClick={() => onOpen(src)} />
    : <span class="photo photo--loading" />;
}

function Attachments({ session, message, onOpen }: { session: Session; message: Message; onOpen: (src: string) => void }) {
  const media = message.media ?? [];
  const pending = message.pendingAttachments?.length ?? 0;
  if (!media.length && !pending) return null;
  const photos = media.filter((item) => item.type === "image");
  const files = media.filter((item) => item.type !== "image");
  return (
    <div class="message__media">
      {photos.map((item) => <Photo key={item.attachmentId ?? item.url} session={session} media={item} onOpen={onOpen} />)}
      {files.map((item) => (
        <button type="button" key={item.attachmentId ?? item.url} class="attachment" onClick={() => openSite("/inbox")}>
          <Icon name={item.type === "audio" ? "mic" : "perm_media"} size={18} />
          {item.type === "audio" ? "Voice note" : "Video"} · open on invid.au
          <Icon name="open_in_new" size={14} />
        </button>
      ))}
      {pending > 0 && <span class="attachment"><Icon name="perm_media" size={18} />Attachment processing</span>}
    </div>
  );
}

interface DetailsProps {
  session: Session;
  thread: Thread;
  photos: Media[];
  onOpen: (src: string) => void;
  onClose: () => void;
  actions: { icon: string; label: string; danger?: boolean; run: () => void }[];
}

function Details({ session, thread, photos, onOpen, onClose, actions }: DetailsProps) {
  return (
    <aside class="details" aria-label="Conversation details">
      <div class="details__head">
        <h2>Details</h2>
        <IconButton icon="close" label="Close details" size="md" onClick={onClose} />
      </div>
      <div class="details__scroll">
        <section>
          <div class="details__label">
            <span class="overline">Members</span>
            <small>{thread.participants.length} members</small>
          </div>
          {thread.participants.map((person) => (
            <div
              class="member"
              key={person.id}
              onContextMenu={(event) => openMenu(event, [
                !person.isCurrentUser && person.username !== "Deleted User" && { icon: "person", label: "View profile", run: () => openSite(profilePath(person.id)) },
                { icon: "content_copy", label: "Copy username", run: () => void copyText(person.username) },
              ])}
            >
              <Avatar name={person.username} src={person.avatar} presence={person.presence ?? "offline"} />
              <span class="member__text">
                <strong>{person.username}</strong>
                <small>{person.isCurrentUser ? "You" : person.isOwner ? "Owner" : "Member"}</small>
              </span>
              {!person.isCurrentUser && person.username !== "Deleted User" && (
                <IconButton icon="person" label="View profile" onClick={() => openSite(profilePath(person.id))} />
              )}
            </div>
          ))}
        </section>
        <section>
          <div class="details__label"><span class="overline">Shared media</span></div>
          {photos.length ? (
            <div
              class="details__media"
              onContextMenu={(event) => {
                const photo = (event.target as Element).closest?.("img.photo") as HTMLImageElement | null;
                if (photo?.src) openMenu(event, photoEntries(photo.src, onOpen));
              }}
            >
              {photos.slice(-9).reverse().map((media) => <Photo key={media.attachmentId ?? media.url} session={session} media={media} onOpen={onOpen} />)}
            </div>
          ) : (
            <p class="details__note">Photos shared in the messages you have loaded appear here.</p>
          )}
        </section>
        <section class="details__actions">
          {actions.map((action) => (
            <button type="button" key={action.label} class={`button button--ghost${action.danger ? " is-danger" : ""}`} onClick={action.run}>
              <Icon name={action.icon} />{action.label}
            </button>
          ))}
        </section>
      </div>
    </aside>
  );
}
