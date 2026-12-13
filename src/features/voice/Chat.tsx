// The pieces of a voice channel's chat beyond plain text: emoji (standard and
// the server's own, by :shortcut:), images, video and sound sent with a
// message, who is typing, and the server log. Also the connection signal
// beside each person's name.

import type { ComponentChildren, Ref } from "preact";
import { createPortal } from "preact/compat";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { DELETED_REPLY_TEXT } from "../../components/confirm";
import { clockTime } from "../../components/time";
import { useFocusReturn, useLayer, useScrimClose } from "../../components/layers";
import { Avatar, Icon, IconButton, useDismiss } from "../../components/ui";
import { loadVoicePrefs, saveVoicePrefs } from "../../services/voice/bookmarks";
import type { LogEntry, LogKind, VoiceClient, VoiceState } from "../../services/voice/client";
import { formatBytes } from "./util";
import { UNSHARED_TEXT } from "../../services/voice/types";
import type { CustomEmoji, MediaItem, Member, OpenedText, Quality, Reaction, Reply, SealedAttachment, TextMessage } from "../../services/voice/types";

// Emoji

/** Standard emoji with the shortcuts people type for them. */
const STANDARD_EMOJI: [string, string][] = [
  ["smile", "😄"], ["grin", "😁"], ["joy", "😂"], ["rofl", "🤣"], ["sweat_smile", "😅"], ["wink", "😉"],
  ["blush", "😊"], ["heart_eyes", "😍"], ["sunglasses", "😎"], ["thinking", "🤔"], ["neutral", "😐"], ["eyeroll", "🙄"],
  ["smirk", "😏"], ["sob", "😭"], ["angry", "😠"], ["rage", "😡"], ["triumph", "😤"], ["cold", "🥶"],
  ["hot", "🥵"], ["scream", "😱"], ["skull", "💀"], ["clown", "🤡"], ["salute", "🫡"], ["eyes", "👀"],
  ["thumbsup", "👍"], ["thumbsdown", "👎"], ["clap", "👏"], ["pray", "🙏"], ["muscle", "💪"], ["wave", "👋"],
  ["ok_hand", "👌"], ["raised_hands", "🙌"], ["point_up", "☝️"], ["fist", "👊"], ["v", "✌️"], ["handshake", "🤝"],
  ["heart", "❤️"], ["broken_heart", "💔"], ["fire", "🔥"], ["100", "💯"], ["star", "⭐"], ["sparkles", "✨"],
  ["zap", "⚡"], ["boom", "💥"], ["tada", "🎉"], ["trophy", "🏆"], ["medal", "🏅"], ["crown", "👑"],
  ["gg", "🤝"], ["target", "🎯"], ["video_game", "🎮"], ["joystick", "🕹️"], ["headphones", "🎧"], ["mic", "🎤"],
  ["brain", "🧠"], ["rocket", "🚀"], ["bomb", "💣"], ["gun", "🔫"], ["shield", "🛡️"], ["crossed_swords", "⚔️"],
  ["coffee", "☕"], ["beer", "🍺"], ["pizza", "🍕"], ["sleep", "😴"], ["zzz", "💤"], ["check", "✅"],
  ["x", "❌"], ["warning", "⚠️"], ["question", "❓"], ["exclamation", "❗"], ["lol", "😆"], ["cry", "😢"],
];

const STANDARD = new Map(STANDARD_EMOJI);
const SHORTCUT_OF = new Map(STANDARD_EMOJI.map(([name, glyph]) => [glyph, name]));
const SHORTCUT = /:([a-z0-9_]{2,32}):/g;

/** Message text with :shortcuts: turned into emoji. Custom emoji are pictures from the server. */
export function RichText({ body, emojis, voice }: { body: string; emojis: CustomEmoji[]; voice: VoiceClient }) {
  const custom = useMemo(() => new Map(emojis.map((emoji) => [emoji.name, emoji])), [emojis]);
  const parts: ComponentChildren[] = [];
  let last = 0;
  let onlyEmoji = true;
  for (const match of body.matchAll(SHORTCUT)) {
    const name = match[1];
    const mine = custom.get(name);
    const standard = STANDARD.get(name);
    if (!mine && !standard) continue;
    const before = body.slice(last, match.index);
    if (before.trim()) onlyEmoji = false;
    parts.push(before);
    parts.push(mine
      ? <img key={match.index} class="emoji" src={voice.mediaUrl("emojis", mine.id)} alt={`:${name}:`} title={`:${name}:`} draggable={false} />
      : <span key={match.index} title={`:${name}:`}>{standard}</span>);
    last = match.index! + match[0].length;
  }
  const after = body.slice(last);
  if (after.trim() && !/^[\p{Extended_Pictographic}‍️\s]+$/u.test(after)) onlyEmoji = false;
  parts.push(after);
  // A message of a few emoji alone shows them large, as Discord does.
  const big = onlyEmoji && last > 0 && parts.filter((part) => typeof part !== "string").length <= 6;
  return <span class={big ? "rich rich--big" : "rich"}>{parts}</span>;
}

/** Matches for the shortcut being typed: custom emoji first, then standard. */
export function emojiMatches(prefix: string, emojis: CustomEmoji[]): { name: string; custom?: CustomEmoji; glyph?: string }[] {
  const wanted = prefix.toLowerCase();
  const custom = emojis.filter((emoji) => emoji.name.startsWith(wanted)).map((emoji) => ({ name: emoji.name, custom: emoji }));
  const standard = STANDARD_EMOJI.filter(([name]) => name.startsWith(wanted)).map(([name, glyph]) => ({ name, glyph }));
  return [...custom, ...standard].slice(0, 8);
}

/** The emoji picker: the server's own first, then standard ones. */
export function EmojiPicker({ emojis, voice, onPick, style, label = "Emoji", box }: {
  emojis: CustomEmoji[];
  voice: VoiceClient;
  onPick: (text: string) => void;
  style?: Record<string, string>;
  label?: string;
  /** The picker's element, for closing it on a click outside. */
  box?: Ref<HTMLDivElement>;
}) {
  const [filter, setFilter] = useState("");
  const find = useRef<HTMLInputElement>(null);
  // Focused on every open: the autofocus attribute only works once per window.
  useLayoutEffect(() => find.current?.focus(), []);
  const wanted = filter.trim().toLowerCase().replace(/:/g, "");
  const custom = emojis.filter((emoji) => emoji.name.includes(wanted));
  const standard = STANDARD_EMOJI.filter(([name]) => name.includes(wanted));
  return (
    <div ref={box} class={`vemoji${style ? " vemoji--floating" : ""}`} style={style} role="dialog" aria-label={label}>
      <input ref={find} class="input" placeholder="Find emoji" aria-label="Find emoji" value={filter} onInput={(event) => setFilter(event.currentTarget.value)} />
      <div class="vemoji__scroll">
        {custom.length > 0 && <p class="overline">This server</p>}
        {custom.length > 0 && (
          <div class="vemoji__grid">
            {custom.map((emoji) => (
              <button type="button" key={emoji.id} title={`:${emoji.name}:`} aria-label={`:${emoji.name}:`} onClick={() => onPick(`:${emoji.name}:`)}>
                <img class="emoji" src={voice.mediaUrl("emojis", emoji.id)} alt="" />
              </button>
            ))}
          </div>
        )}
        {standard.length > 0 && <p class="overline">Emoji</p>}
        <div class="vemoji__grid">
          {standard.map(([name, glyph]) => (
            <button type="button" key={name} title={`:${name}:`} aria-label={`:${name}:`} onClick={() => onPick(glyph)}>{glyph}</button>
          ))}
        </div>
        {custom.length === 0 && standard.length === 0 && <p class="muted">No emoji match.</p>}
      </div>
    </div>
  );
}

// Colours

/** Name colours, as Discord gives roles: distinct, readable on dark, and never this app's red. */
const NAME_COLORS = ["#5b8def", "#3ec27a", "#f0a73a", "#e45fb3", "#27b9d6", "#a77bf3", "#1fc8a4", "#ef8a4a", "#93c94b", "#e8c547"];
/** The red of your own messages in direct messages. */
const OWN_COLOR = "var(--ui-accent)";

export function nameColor(userId: number, me: number | undefined): string {
  if (userId === me) return OWN_COLOR;
  return NAME_COLORS[Math.abs(Math.imul(userId, 2654435761)) % NAME_COLORS.length];
}

// Typing

/** "ana is typing…", with names in their colours, as Discord shows it. Never this person: they know they are typing. */
export function TypingLine({ state, channelId }: { state: VoiceState; channelId: string }) {
  const me = state.me?.id;
  const people = Object.keys(state.typing[channelId] ?? {}).map(Number).filter((id) => id !== me)
    .map((id) => ({ id, name: state.members.find((member) => member.id === id)?.username ?? "Someone" }));
  if (people.length === 0) return <div class="vtyping" aria-live="polite" />;
  const names = people.slice(0, 3).map((person, index) => (
    <>
      {index > 0 && (index === people.length - 1 ? " and " : ", ")}
      <strong style={{ color: nameColor(person.id, me) }}>{person.name}</strong>
    </>
  ));
  return (
    <div class="vtyping" aria-live="polite">
      <span class="vtyping__dots" aria-hidden="true"><i /><i /><i /></span>
      {people.length > 3 ? <span>Several people are typing…</span> : <span>{names} {people.length === 1 ? "is typing" : "are typing"}…</span>}
    </div>
  );
}

// Attachments

/**
 * The attachments a message shows, in the order sent: for a sealed message
 * those whose keys it carries, for an old plain one those the server lists.
 */
export function shownAttachments(message: TextMessage): MediaItem[] {
  const plain = message.plain;
  if (plain?.status === "plain" || (!message.sealed && !plain)) return message.attachments;
  if (plain?.status !== "ok") return [];
  const sealed = new Map(plain.attachments.map((item) => [item.id, item]));
  return message.attachments.flatMap((item) => (sealed.has(item.id) ? [sealed.get(item.id)!] : []));
}

/** A decrypted attachment's blob: URL while the component shows it: undefined while it loads, null if it can't be read. */
function useMediaUrl(voice: VoiceClient, item: MediaItem): string | null | undefined {
  const [url, setUrl] = useState<string | null | undefined>(undefined);
  useEffect(() => {
    let live = true;
    setUrl(undefined);
    voice.acquireMedia(item).then((made) => { if (live) setUrl(made); }, () => { if (live) setUrl(null); });
    return () => {
      live = false;
      voice.releaseMedia(item.id);
    };
  }, [voice, item.id, item.key]);
  return url;
}

/** An attachment's picture, once decrypted. */
function MediaImage({ voice, item, alt, loading }: { voice: VoiceClient; item: MediaItem; alt: string; loading?: "lazy" }) {
  const url = useMediaUrl(voice, item);
  if (url === null) return <span class="vmedia-missing" title="This attachment can't be decrypted"><Icon name="error" size={20} /></span>;
  if (!url) return <span class="vmedia-loading" aria-label={`Decrypting ${item.name}`} />;
  return <img src={url} alt={alt} loading={loading} draggable={false} />;
}

export function AttachmentView({ attachment, voice }: { attachment: MediaItem; voice: VoiceClient }) {
  const url = useMediaUrl(voice, attachment);
  return (
    <figure class={`vattach vattach--${attachment.kind}`}>
      {url === null ? <p class="line__text line__text--gone">This attachment can't be decrypted</p>
        : !url ? <span class="vmedia-loading" aria-label={`Decrypting ${attachment.name}`} />
          : attachment.kind === "video"
            ? <video src={url} controls preload="metadata" aria-label={attachment.name} />
            : <audio src={url} controls preload="metadata" aria-label={attachment.name} />}
      <figcaption><Icon name={attachment.kind === "video" ? "movie" : "volume_up"} size={16} />{attachment.name}<small>{formatBytes(attachment.size)}</small></figcaption>
    </figure>
  );
}

/**
 * A message's images laid out together, as Discord does: one large, two side
 * by side, three as one tall and two stacked, four in a square. Each opens
 * the viewer at that picture.
 */
export function Gallery({ images, voice, onOpen }: { images: MediaItem[]; voice: VoiceClient; onOpen: (index: number) => void }) {
  if (images.length === 0) return null;
  return (
    <div class="vgallery" data-count={Math.min(images.length, 4)} role="group" aria-label={images.length > 1 ? `${images.length} images` : images[0].name}>
      {images.map((image, index) => (
        <button type="button" key={image.id} class="vgallery__tile" aria-label={images.length > 1 ? `Open ${image.name}, image ${index + 1} of ${images.length}` : `Open ${image.name}`} onClick={() => onOpen(index)}>
          <MediaImage voice={voice} item={image} alt={image.name} loading="lazy" />
        </button>
      ))}
    </div>
  );
}

/** Images at full size, over everything, with the others from the same message a click or arrow key away. */
export function Lightbox({ images, start, voice, onClose }: { images: MediaItem[]; start: number; voice: VoiceClient; onClose: () => void }) {
  const [index, setIndex] = useState(start);
  const box = useRef<HTMLDivElement>(null);
  const count = images.length;
  const go = (step: number) => setIndex((current) => (current + step + count) % count);
  useLayer(true, onClose);
  useFocusReturn(box, (root) => root);
  const scrim = useScrimClose(onClose);
  // Ready before the first paint, so a key pressed at once still works.
  useLayoutEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "ArrowLeft" && count > 1) go(-1);
      else if (event.key === "ArrowRight" && count > 1) go(1);
      else return;
      event.preventDefault();
      event.stopPropagation();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [count]);
  const image = images[index];
  return (
    <div ref={box} tabIndex={-1} class="scrim vlightbox" role="dialog" aria-modal="true" aria-label={image.name} {...scrim}>
      <div class="vlightbox__bar">
        <span class="vlightbox__name">{image.name}<small>{formatBytes(image.size)}</small></span>
        {count > 1 && <span class="vlightbox__count" aria-live="polite">{index + 1} of {count}</span>}
        <IconButton icon="close" label="Close" onClick={onClose} />
      </div>
      <div class="vlightbox__stage" data-scrim>
        {count > 1 && <button type="button" class="vlightbox__nav is-prev" aria-label="Previous image" onClick={() => go(-1)}><Icon name="chevron_left" size={32} /></button>}
        <span class="vlightbox__image" key={image.id}><MediaImage voice={voice} item={image} alt={image.name} /></span>
        {count > 1 && <button type="button" class="vlightbox__nav is-next" aria-label="Next image" onClick={() => go(1)}><Icon name="chevron_right" size={32} /></button>}
      </div>
      {count > 1 && (
        <div class="vlightbox__strip" role="tablist" aria-label="Images">
          {images.map((item, at) => (
            <button type="button" role="tab" key={item.id} aria-selected={at === index} aria-label={`Image ${at + 1}: ${item.name}`} onClick={() => setIndex(at)}>
              <MediaImage voice={voice} item={item} alt="" />
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

// Encrypted text

/** The words for a message whose text is not readable. */
export const WAITING_TEXT = "Waiting for a member to share the keys";
export const FAILED_TEXT = "This message can't be decrypted";

/** A message's text as this app read it: its body, or why there is none. */
export function textOf(body: string, plain: OpenedText | undefined): { body: string; state: "ok" | "plain" | "waiting" | "failed" | "opening"; verified: boolean; unshared?: boolean } {
  if (!plain) return { body: "", state: "opening", verified: true };
  if (plain.status === "ok") return { body: plain.body, state: "ok", verified: plain.verified };
  if (plain.status === "plain") return { body, state: "plain", verified: true };
  if (plain.status === "failed") return { body: "", state: "failed", verified: true, unshared: plain.reason === "unshared" };
  return { body: "", state: plain.status, verified: true };
}

/** Why a message's text can't be shown: still waiting, never shared with you, or unreadable. */
export function sealedText(read: { state: string; unshared?: boolean }): string {
  if (read.state === "waiting") return WAITING_TEXT;
  return read.unshared ? UNSHARED_TEXT : FAILED_TEXT;
}

// Replies and reactions

/** The line above a reply that says what it answers. */
export function ReplyPreview({ reply, original, avatar, voice, me, onJump }: {
  reply: Reply;
  /** The message replied to, when it is loaded here. */
  original: TextMessage | undefined;
  avatar: string | null;
  voice: VoiceClient;
  me: number | undefined;
  onJump: (id: number) => void;
}) {
  const read = textOf(reply.body, reply.plain);
  const body = read.state === "waiting" || read.state === "failed" ? sealedText(read) : read.body.slice(0, 160);
  const text = reply.deleted ? DELETED_REPLY_TEXT : body || (reply.attachments ? `${reply.attachments === 1 ? "An attachment" : `${reply.attachments} attachments`}` : "");
  const first = reply.deleted || reply.attachments === 0 ? undefined : replyAttachment(reply, original);
  return (
    <button type="button" class={`line__reply${reply.deleted ? " is-gone" : ""}`} aria-label={reply.deleted ? "Replying to a deleted message" : `Replying to ${reply.author.username}: ${text}`} disabled={reply.deleted} onClick={() => onJump(reply.id)}>
      <span class="line__reply-curve" aria-hidden="true" />
      {!reply.deleted && <Avatar name={reply.author.username} src={avatar} size={16} round />}
      {!reply.deleted && <strong style={{ color: nameColor(reply.author.id, me) }}>{reply.author.username}</strong>}
      {!reply.deleted && reply.attachments > 0 && (
        <span class="line__reply-thumb" aria-hidden="true">
          {first?.kind === "image" ? <ReplyThumb voice={voice} item={first} /> : <Icon name={first?.kind === "video" ? "movie" : "attach_file"} size={14} />}
        </span>
      )}
      <span class={`line__reply-text${read.state === "waiting" || read.state === "failed" ? " is-sealed" : ""}`}>{text}</span>
    </button>
  );
}

/**
 * A reply's picture, downloaded and decrypted only once it scrolls into view,
 * so a long history of replies doesn't fetch every original at once.
 */
function ReplyThumb({ voice, item }: { voice: VoiceClient; item: MediaItem }) {
  const box = useRef<HTMLSpanElement>(null);
  const [seen, setSeen] = useState(false);
  useEffect(() => {
    const element = box.current;
    if (seen || !element) return undefined;
    if (typeof IntersectionObserver === "undefined") {
      setSeen(true);
      return undefined;
    }
    const watcher = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) setSeen(true);
    }, { rootMargin: "200px" });
    watcher.observe(element);
    return () => watcher.disconnect();
  }, [seen]);
  return seen ? <MediaImage voice={voice} item={item} alt="" loading="lazy" /> : <span ref={box} class="vmedia-loading" />;
}

/**
 * The first attachment of the message replied to, to show small: from the
 * message itself when it is loaded, otherwise from the reply's sealed text,
 * which carries the keys. Undefined when neither says (an old plain message
 * not loaded, or text not yet opened).
 */
function replyAttachment(reply: Reply, original: TextMessage | undefined): MediaItem | undefined {
  if (original) return shownAttachments(original)[0];
  return reply.plain?.status === "ok" ? reply.plain.attachments[0] : undefined;
}

function emojiLabel(emoji: string): string {
  return emoji.startsWith(":") ? emoji : SHORTCUT_OF.has(emoji) ? `:${SHORTCUT_OF.get(emoji)}:` : emoji;
}

function EmojiGlyph({ emoji, emojis, voice }: { emoji: string; emojis: CustomEmoji[]; voice: VoiceClient }) {
  const custom = emoji.startsWith(":") ? emojis.find((item) => `:${item.name}:` === emoji) : undefined;
  if (custom) return <img class="emoji" src={voice.mediaUrl("emojis", custom.id)} alt={emoji} draggable={false} />;
  if (emoji.startsWith(":")) return <span class="emoji-missing">{emoji}</span>;
  return <span>{emoji}</span>;
}

function names(ids: number[], members: Member[], me: number | undefined): string {
  const list = ids.map((id) => (id === me ? "You" : members.find((member) => member.id === id)?.username ?? "Someone"));
  if (list.length <= 3) return list.length > 1 ? `${list.slice(0, -1).join(", ")} and ${list.at(-1)}` : list[0];
  return `${list.slice(0, 3).join(", ")} and ${list.length - 3} more`;
}

/** The emoji under a message, as Discord shows them: click one to add yours or take it back. */
export function Reactions({ reactions, state, voice, onReact, onAdd }: {
  reactions: Reaction[];
  state: VoiceState;
  voice: VoiceClient;
  onReact: (emoji: string, on: boolean) => void;
  onAdd: (anchor: HTMLElement) => void;
}) {
  if (reactions.length === 0) return null;
  const me = state.me?.id;
  return (
    <div class="vreactions" role="group" aria-label="Reactions">
      {reactions.map((reaction) => {
        const mine = me !== undefined && reaction.userIds.includes(me);
        const label = emojiLabel(reaction.emoji);
        return (
          <button
            type="button"
            key={reaction.emoji}
            class={`vreact${mine ? " is-mine" : ""}`}
            aria-pressed={mine}
            aria-label={`${label}, ${reaction.userIds.length} ${reaction.userIds.length === 1 ? "reaction" : "reactions"}`}
            title={`${names(reaction.userIds, state.members, me)} reacted with ${label}`}
            onClick={() => onReact(reaction.emoji, !mine)}
          >
            <EmojiGlyph emoji={reaction.emoji} emojis={state.emojis} voice={voice} />
            <span class="vreact__count">{reaction.userIds.length}</span>
          </button>
        );
      })}
      <button type="button" class="vreact vreact--add" aria-label="Add reaction" title="Add reaction" onClick={(event) => onAdd(event.currentTarget)}>
        <Icon name="mood" size={16} /><Icon name="add" size={12} />
      </button>
    </div>
  );
}

/** The emoji picker, floating beside what opened it, for a reaction. */
export function ReactionPicker({ anchor, state, voice, onPick, onClose }: { anchor: HTMLElement; state: VoiceState; voice: VoiceClient; onPick: (emoji: string) => void; onClose: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  useDismiss(true, onClose, box);
  const rect = anchor.getBoundingClientRect();
  const width = 340;
  const height = 360;
  const left = Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8));
  const top = rect.top - height - 6 > 8 ? rect.top - height - 6 : Math.min(rect.bottom + 6, window.innerHeight - height - 8);
  // On the page itself, so nothing in the chat's layout can cover it or move it.
  return createPortal(<EmojiPicker box={box} emojis={state.emojis} voice={voice} label="Add reaction" style={{ left: `${left}px`, top: `${top}px` }} onPick={onPick} />, document.body);
}

/** Discord's three most used reactions, one click from any message. */
const QUICK_REACTIONS = ["👍", "❤️", "😂"];

/**
 * The actions that show when hovering a message: three quick reactions, the
 * emoji picker, Reply and (your own) Edit; More holds everything else.
 */
export function MessageTools({ message, own, state, onReact, onPicker, onReply, onEdit, onMore }: {
  message: TextMessage;
  own: boolean;
  state: VoiceState;
  onReact: (emoji: string) => void;
  onPicker: (anchor: HTMLElement) => void;
  onReply: () => void;
  onEdit: () => void;
  onMore: (event: MouseEvent) => void;
}) {
  const me = state.me?.id;
  return (
    <div class="line__tools" role="toolbar" aria-label="Message actions">
      {QUICK_REACTIONS.map((emoji) => {
        const mine = me !== undefined && message.reactions.some((reaction) => reaction.emoji === emoji && reaction.userIds.includes(me));
        return (
          <button type="button" key={emoji} class="line__tool line__tool--emoji" aria-label={`React with ${emojiLabel(emoji)}`} title={emojiLabel(emoji)} aria-pressed={mine} onClick={() => onReact(emoji)}>{emoji}</button>
        );
      })}
      <span class="line__tools-rule" />
      <button type="button" class="line__tool" aria-label="Add reaction" title="Add reaction" onClick={(event) => onPicker(event.currentTarget)}><Icon name="mood" size={18} /></button>
      <button type="button" class="line__tool" aria-label="Reply" title="Reply" onClick={onReply}><Icon name="reply" size={18} /></button>
      {own && <button type="button" class="line__tool" aria-label="Edit" title="Edit" onClick={onEdit}><Icon name="edit" size={18} /></button>}
      <span class="line__tools-rule" />
      <button type="button" class="line__tool" aria-label="More" title="More" onClick={onMore}><Icon name="more_horiz" size={18} /></button>
    </div>
  );
}

/** An attachment on its way up, before the message is sent. */
export interface Pending {
  key: number;
  file: File;
  preview?: string;
  done: number;
  /** The uploaded, encrypted attachment and its key, once it is up. */
  attachment?: SealedAttachment;
  cancel: AbortController;
}

export function PendingTray({ pending, onRemove }: { pending: Pending[]; onRemove: (item: Pending) => void }) {
  if (pending.length === 0) return null;
  return (
    <ul class="vpending" aria-label="Attachments">
      {pending.map((item) => (
        <li key={item.key} class={item.attachment ? "is-ready" : ""}>
          {item.preview ? <img src={item.preview} alt="" /> : <Icon name={item.file.type.startsWith("video/") ? "movie" : "volume_up"} />}
          <span>{item.file.name}</span>
          {!item.attachment && <progress max={1} value={item.done} aria-label={`Uploading ${item.file.name}`} />}
          <IconButton icon="close" label={`Remove ${item.file.name}`} onClick={() => onRemove(item)} />
        </li>
      ))}
    </ul>
  );
}

// Connection

/** How good a connection is, from 3 (good) to 1 (poor). */
export function signalLevel(quality: Quality | undefined): number | null {
  if (!quality || (quality.ping === null && quality.loss === null)) return null;
  const ping = quality.ping ?? 0;
  const loss = quality.loss ?? 0;
  if (loss >= 5 || ping >= 250) return 1;
  if (loss >= 1 || ping >= 120) return 2;
  return 3;
}

export function qualityText(quality: Quality): string {
  return [quality.ping !== null && `Ping ${quality.ping} ms`, quality.loss !== null && `${quality.loss}% packet loss`].filter(Boolean).join(" · ");
}

/** Three bars, as a phone shows signal. */
export function Signal({ quality }: { quality: Quality | undefined }) {
  const level = signalLevel(quality);
  if (level === null) return null;
  const label = `Connection ${["", "poor", "fair", "good"][level]}: ${qualityText(quality!)}`;
  return (
    <span class="vsignal" data-level={level} role="img" aria-label={label} title={label}>
      <i /><i /><i />
    </span>
  );
}

// Server log

const LOG_FILTERS: { kind: LogKind; label: string }[] = [
  { kind: "people", label: "People" },
  { kind: "moves", label: "Moves" },
  { kind: "status", label: "Status" },
  { kind: "files", label: "Files" },
];

/**
 * The server log as a panel beside the chat: what happened on the server
 * while connected, newest at the bottom, with filters by kind that are
 * remembered, muting, and a way to clear it, all in its options menu.
 */
export function ServerLogPanel({ state, voice, onClose }: { state: VoiceState; voice: VoiceClient; onClose: () => void }) {
  const [hidden, setHidden] = useState<string[]>(() => loadVoicePrefs().logHidden);
  const [muted, setMuted] = useState(() => loadVoicePrefs().logMuted);
  // An anchored menu rather than openMenu, so ticking a filter keeps it open.
  const [menu, setMenu] = useState(false);
  const menuRoot = useRef<HTMLDivElement>(null);
  useDismiss(menu, () => setMenu(false), menuRoot);
  const list = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);
  const shown = state.log.filter((entry) => !hidden.includes(entry.kind));
  const me = state.me?.id;
  const showing = LOG_FILTERS.filter((filter) => !hidden.includes(filter.kind));

  useLayoutEffect(() => {
    if (pinned.current && list.current) list.current.scrollTop = list.current.scrollHeight;
  }, [shown.length]);

  function filter(next: string[]) {
    setHidden(next);
    saveVoicePrefs({ ...loadVoicePrefs(), logHidden: next });
  }

  function mute(on: boolean) {
    setMenu(false);
    setMuted(on);
    saveVoicePrefs({ ...loadVoicePrefs(), logMuted: on });
  }

  return (
    <aside class="vlogpanel" aria-label="Server log">
      <header class="vlogpanel__head">
        <strong>Server log</strong>
        {muted && (
          <span class="vlogpanel__muted" role="img" aria-label="Muted" title="The feed is muted. New events aren't added or counted.">
            <Icon name="notifications_off" size={16} />
          </span>
        )}
        <div class="popover-anchor" ref={menuRoot}>
          <button
            type="button"
            class={`icon-button${menu ? " is-active" : ""}`}
            aria-haspopup="menu"
            aria-expanded={menu}
            aria-label="Server log options"
            title="Server log options"
            onClick={() => setMenu(!menu)}
          >
            <Icon name={hidden.length ? "filter_list" : "more_horiz"} size={18} />
          </button>
          {menu && (
            <div class="popover menu vlogpanel__menu" role="menu" aria-label="Server log options">
              {LOG_FILTERS.map((item) => {
                const on = !hidden.includes(item.kind);
                return (
                  <button
                    type="button"
                    key={item.kind}
                    role="menuitemcheckbox"
                    aria-checked={on}
                    class="menu__item"
                    onClick={() => filter(on ? [...hidden, item.kind] : hidden.filter((kind) => kind !== item.kind))}
                  >
                    <Icon name={on ? "check_box" : "check_box_outline_blank"} size={18} />{item.label}
                  </button>
                );
              })}
              <span class="menu__rule" role="separator" />
              <button type="button" role="menuitem" class="menu__item" onClick={() => mute(!muted)}>
                <Icon name={muted ? "notifications" : "notifications_off"} size={18} />{muted ? "Unmute the feed" : "Mute the feed"}
              </button>
              <button type="button" role="menuitem" class="menu__item" onClick={() => { setMenu(false); voice.clearLog(); }}>
                <Icon name="delete_sweep" size={18} />Clear the log
              </button>
            </div>
          )}
        </div>
        <IconButton icon="close" label="Close the server log" onClick={onClose} />
      </header>
      {hidden.length > 0 && (
        <div class="vlogpanel__filtered">
          <span>Showing {showing.map((item) => item.label).join(", ") || "nothing"}</span>
          <button type="button" class="link" onClick={() => filter([])}>Show all</button>
        </div>
      )}
      <div
        class="vlogpanel__list"
        ref={list}
        role="log"
        aria-label="Server events"
        onScroll={(event) => {
          const box = event.currentTarget;
          pinned.current = box.scrollHeight - box.scrollTop - box.clientHeight < 24;
        }}
      >
        {shown.length === 0 && (
          <p class="vlogpanel__empty">{state.log.length === 0 ? "Nothing has happened since you connected." : "Nothing matches these filters."}</p>
        )}
        {shown.map((entry) => <LogLine key={entry.seq} entry={entry} me={me} />)}
      </div>
    </aside>
  );
}

function LogLine({ entry, me }: { entry: LogEntry; me: number | undefined }) {
  const at = new Date(entry.at);
  return (
    <p class={`vlogline vlogline--${entry.kind}`} title={at.toLocaleString()}>
      <small class="vlogline__time">{clockTime(at.toISOString())}</small>
      <Icon name={entry.icon} size={14} class="vlogline__icon" />
      <span class="vlogline__text">
        {entry.who && <strong>{entry.who.id === me ? "You" : entry.who.name}</strong>}
        {entry.who && !entry.text.startsWith("'") ? " " : ""}<span>{entry.who?.id === me ? youVerb(entry.text) : entry.text}</span>
      </span>
    </p>
  );
}

/** "is away" reads "are away" after "You". */
function youVerb(text: string): string {
  return text.replace(/^is /, "are ").replace(/^was /, "were ");
}

