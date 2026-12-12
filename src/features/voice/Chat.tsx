// The pieces of a voice channel's chat beyond plain text: emoji (standard and
// the server's own, by :shortcut:), images, video and sound sent with a
// message, who is typing, and the server log. Also the connection signal
// beside each person's name.

import type { ComponentChildren } from "preact";
import { useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { clockTime } from "../../components/time";
import { Icon, IconButton } from "../../components/ui";
import type { LogEntry, VoiceClient, VoiceState } from "../../services/voice/client";
import type { Attachment, CustomEmoji, Quality } from "../../services/voice/types";

// Emoji

/** Standard emoji with the shortcuts people type for them. */
export const STANDARD_EMOJI: [string, string][] = [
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
export function EmojiPicker({ emojis, voice, onPick }: { emojis: CustomEmoji[]; voice: VoiceClient; onPick: (text: string) => void }) {
  const [filter, setFilter] = useState("");
  const wanted = filter.trim().toLowerCase().replace(/:/g, "");
  const custom = emojis.filter((emoji) => emoji.name.includes(wanted));
  const standard = STANDARD_EMOJI.filter(([name]) => name.includes(wanted));
  return (
    <div class="vemoji" role="dialog" aria-label="Emoji" data-popover>
      <input class="input" placeholder="Find emoji" aria-label="Find emoji" value={filter} onInput={(event) => setFilter(event.currentTarget.value)} autoFocus />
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
export const OWN_COLOR = "var(--ui-accent)";

export function nameColor(userId: number, me: number | undefined): string {
  if (userId === me) return OWN_COLOR;
  return NAME_COLORS[Math.abs(Math.imul(userId, 2654435761)) % NAME_COLORS.length];
}

// Typing

/** "ana is typing…", with names in their colours and yours in red, as Discord shows it. */
export function TypingLine({ state, channelId, selfTyping }: { state: VoiceState; channelId: string; selfTyping: boolean }) {
  const me = state.me?.id;
  const others = Object.keys(state.typing[channelId] ?? {}).map(Number).filter((id) => id !== me);
  const people = [
    ...(selfTyping && me !== undefined ? [{ id: me, name: "You" }] : []),
    ...others.map((id) => ({ id, name: state.members.find((member) => member.id === id)?.username ?? "Someone" })),
  ];
  if (people.length === 0) return <div class="vtyping" aria-live="polite" />;
  const names = people.slice(0, 3).map((person, index) => (
    <>
      {index > 0 && (index === people.length - 1 ? " and " : ", ")}
      <strong style={{ color: nameColor(person.id, me) }}>{person.name}</strong>
    </>
  ));
  const verb = people.length === 1 && people[0].id !== me ? "is typing" : "are typing";
  return (
    <div class="vtyping" aria-live="polite">
      <span class="vtyping__dots" aria-hidden="true"><i /><i /><i /></span>
      {people.length > 3 ? <span>Several people are typing…</span> : <span>{names} {verb}…</span>}
    </div>
  );
}

// Attachments

const bytes = (count: number) => (count < 1048576 ? `${Math.max(1, Math.round(count / 1024))} KB` : `${(count / 1048576).toFixed(1)} MB`);

export function AttachmentView({ attachment, voice, onOpen }: { attachment: Attachment; voice: VoiceClient; onOpen: (attachment: Attachment) => void }) {
  const url = voice.mediaUrl("attachments", attachment.id);
  if (attachment.kind === "image") {
    return (
      <button type="button" class="vattach vattach--image" aria-label={`Open ${attachment.name}`} onClick={() => onOpen(attachment)}>
        <img src={url} alt={attachment.name} loading="lazy" />
      </button>
    );
  }
  return (
    <figure class={`vattach vattach--${attachment.kind}`}>
      {attachment.kind === "video"
        ? <video src={url} controls preload="metadata" aria-label={attachment.name} />
        : <audio src={url} controls preload="metadata" aria-label={attachment.name} />}
      <figcaption><Icon name={attachment.kind === "video" ? "movie" : "volume_up"} size={16} />{attachment.name}<small>{bytes(attachment.size)}</small></figcaption>
    </figure>
  );
}

/** An image at full size, over everything. */
export function Lightbox({ attachment, voice, onClose }: { attachment: Attachment; voice: VoiceClient; onClose: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  // Ready before the first paint, so an Escape pressed at once still closes it.
  useLayoutEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    box.current?.focus();
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);
  return (
    <div ref={box} tabIndex={-1} class="scrim vlightbox" role="dialog" aria-modal="true" aria-label={attachment.name} onClick={onClose}>
      <img src={voice.mediaUrl("attachments", attachment.id)} alt={attachment.name} onClick={(event) => event.stopPropagation()} />
      <IconButton icon="close" label="Close" onClick={onClose} />
    </div>
  );
}

/** An attachment on its way up, before the message is sent. */
export interface Pending {
  key: number;
  file: File;
  preview?: string;
  done: number;
  attachment?: Attachment;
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

export function ServerLog({ log }: { log: LogEntry[] }) {
  return (
    <div class="vlog" role="log" aria-label="Server log">
      {log.length === 0 && <p class="muted">Nothing yet.</p>}
      {log.map((entry, index) => (
        <p key={index}>
          <small>{clockTime(new Date(entry.at).toISOString())}</small>
          <Icon name={entry.icon} size={14} />
          <span>{entry.text}</span>
        </p>
      ))}
    </div>
  );
}
