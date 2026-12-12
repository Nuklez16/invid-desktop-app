import { useEffect, useRef, useState } from "preact/hooks";
import { editEntries, openMenu } from "../../components/contextMenu";
import { toast, toastError } from "../../components/toast";
import { IconButton, useDismiss } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import type { Channel, TextMessage } from "../../services/voice/types";
import { EmojiPicker, emojiMatches, nameColor, PendingTray, TypingLine, type Pending } from "./Chat";

/** Up to this many attachments go with one message. */
const MAX_ATTACHMENTS = 4;

export interface Attachments {
  pending: Pending[];
  /** Whether any attachment is still on its way up. */
  uploading: boolean;
  attach(files: FileList | File[] | null | undefined): void;
  remove(item: Pending): void;
  /** Lets go of the previews once their message is sent. */
  clear(): void;
}

/**
 * Attachments for the next message, uploaded encrypted as soon as they are
 * chosen. Leaving the channel cancels uploads still going and frees previews.
 */
export function useAttachments(voice: VoiceClient, channelId: string): Attachments {
  const [pending, setPendingState] = useState<Pending[]>([]);
  // The latest list, for callbacks and the cleanup when the channel closes.
  const latest = useRef<Pending[]>([]);
  const nextKey = useRef(1);
  const setPending = (change: (current: Pending[]) => Pending[]) => {
    latest.current = change(latest.current);
    setPendingState(latest.current);
  };
  useEffect(() => () => latest.current.forEach((item) => {
    item.cancel.abort();
    if (item.preview) URL.revokeObjectURL(item.preview);
  }), []);

  function remove(item: Pending) {
    item.cancel.abort();
    if (item.preview) URL.revokeObjectURL(item.preview);
    setPending((current) => current.filter((entry) => entry.key !== item.key));
  }

  function attach(files: FileList | File[] | null | undefined) {
    const room = MAX_ATTACHMENTS - latest.current.length;
    const chosen = Array.from(files ?? []);
    if (chosen.length > room) toast("Up to 4 attachments", "A message can carry up to four images, videos or sounds.");
    for (const file of chosen.slice(0, Math.max(0, room))) {
      const item: Pending = {
        key: nextKey.current++,
        file,
        preview: file.type.startsWith("image/") ? URL.createObjectURL(file) : undefined,
        done: 0,
        cancel: new AbortController(),
      };
      setPending((current) => [...current, item]);
      voice.uploadAttachment(channelId, file, (done) => {
        setPending((current) => current.map((entry) => (entry.key === item.key ? { ...entry, done } : entry)));
      }, item.cancel.signal).then((attachment) => {
        setPending((current) => current.map((entry) => (entry.key === item.key ? { ...entry, attachment, done: 1 } : entry)));
      }, (failure) => {
        if (!item.cancel.signal.aborted) toastError(`Couldn't attach ${file.name}`, failure);
        remove(item);
      });
    }
  }

  function clear() {
    latest.current.forEach((item) => item.preview && URL.revokeObjectURL(item.preview));
    setPending(() => []);
  }

  return { pending, uploading: pending.some((item) => !item.attachment), attach, remove, clear };
}

/**
 * The message box under a channel's chat: attachments waiting to go, emoji
 * by picker or :shortcut:, the reply being written, and who is typing.
 */
export function ChannelComposer({ voice, state, channel, field, draft: initialDraft, onDraft, attachments, replying, onCancelReply, onSent, onEditLast }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  field: { current: HTMLTextAreaElement | null };
  /** The channel's unsent text from last time. */
  draft: string;
  onDraft: (text: string) => void;
  attachments: Attachments;
  replying: TextMessage | null;
  onCancelReply: () => void;
  onSent: () => void;
  /** Up in an empty box: edit your last message, as in Discord. Says whether there was one. */
  onEditLast: () => boolean;
}) {
  const [draft, setDraftState] = useState(initialDraft);
  const [sending, setSending] = useState(false);
  const [picker, setPicker] = useState(false);
  /** The emoji shortcut being typed, and the highlighted suggestion. */
  const [suggest, setSuggest] = useState<{ prefix: string; index: number } | null>(null);
  /** When this person last typed here, for their own line in the typing notice. */
  const [typedAt, setTypedAt] = useState(0);
  const [, setTick] = useState(0);
  const attachPicker = useRef<HTMLInputElement>(null);
  const pickerBox = useRef<HTMLDivElement>(null);
  const pickerToggle = useRef<HTMLSpanElement>(null);
  useDismiss(picker, () => setPicker(false), pickerBox, pickerToggle);
  const { pending, uploading } = attachments;
  const voiced = channel.kind === "voice";

  const setDraft = (text: string) => {
    setDraftState(text);
    onDraft(text);
  };

  // The typing notice for yourself fades as it does for others.
  useEffect(() => {
    if (!typedAt) return undefined;
    const timer = window.setTimeout(() => setTick((tick) => tick + 1), 6_050);
    return () => window.clearTimeout(timer);
  }, [typedAt]);

  /** Puts text where the caret is, replacing `replace` characters before it. */
  function insert(text: string, replace = 0) {
    const box = field.current;
    if (!box) return setDraft(draft + text);
    const start = box.selectionStart - replace;
    box.setRangeText(text, Math.max(0, start), box.selectionEnd, "end");
    setDraft(box.value);
    setSuggest(null);
    box.focus();
  }

  const matches = suggest ? emojiMatches(suggest.prefix, state.emojis) : [];

  async function send() {
    const body = draft.trim();
    const ready = pending.flatMap((item) => (item.attachment ? [item.attachment] : []));
    if ((!body && ready.length === 0) || sending || uploading) return;
    setSending(true);
    try {
      await voice.sendText(channel.id, body, ready, replying?.id ?? null);
      setDraft("");
      setTypedAt(0);
      attachments.clear();
      onSent();
    } catch (failure) {
      toastError("Couldn't send the message", failure);
    } finally {
      setSending(false);
      field.current?.focus();
    }
  }

  const selfTyping = Boolean(draft.trim()) && Date.now() - typedAt < 6_000;

  return (
    <>
      <TypingLine state={state} channelId={channel.id} selfTyping={selfTyping} />
      <div class="chat__composer">
        <PendingTray pending={pending} onRemove={attachments.remove} />
        {matches.length > 0 && (
          <ul class="vsuggest" role="listbox" aria-label="Emoji suggestions">
            {matches.map((match, index) => (
              <li key={match.name} role="option" aria-selected={index === suggest!.index}>
                <button type="button" onMouseDown={(event) => { event.preventDefault(); insert(match.custom ? `:${match.name}: ` : `${match.glyph} `, suggest!.prefix.length + 1); }}>
                  {match.custom ? <img class="emoji" src={voice.mediaUrl("emojis", match.custom.id)} alt="" /> : <span>{match.glyph}</span>}
                  :{match.name}:
                </button>
              </li>
            ))}
          </ul>
        )}
        {picker && <EmojiPicker box={pickerBox} emojis={state.emojis} voice={voice} onPick={(text) => { insert(text); setPicker(false); }} />}
        {replying && (
          <div class="chat__replying" role="status">
            <span>Replying to <strong style={{ color: nameColor(replying.author.id, state.me?.id) }}>{replying.author.id === state.me?.id ? "yourself" : replying.author.username}</strong></span>
            <IconButton icon="close" label="Cancel reply" onClick={onCancelReply} />
          </div>
        )}
        <div class={`chat__box${replying ? " is-replying" : ""}`}>
          <IconButton icon="attach_file" label="Attach an image, video or sound" size="md" onClick={() => attachPicker.current?.click()} />
          <input
            ref={attachPicker}
            type="file"
            multiple
            hidden
            accept="image/png,image/jpeg,image/gif,image/webp,video/mp4,video/webm,audio/mpeg,audio/ogg,audio/wav,audio/webm,audio/mp4"
            aria-label="Choose images, videos or sounds"
            onChange={(event) => { attachments.attach(event.currentTarget.files); event.currentTarget.value = ""; }}
          />
          <textarea
            ref={field}
            rows={1}
            placeholder={`Message ${voiced ? "" : "#"}${channel.name}`}
            aria-label={`Message ${voiced ? "" : "#"}${channel.name}`}
            maxLength={state.messageLimit}
            value={draft}
            onInput={(event) => {
              const box = event.currentTarget;
              setDraft(box.value);
              if (box.value.trim()) {
                setTypedAt(Date.now());
                voice.typing(channel.id);
              }
              const typed = /(?:^|\s):([a-z0-9_]{2,32})$/i.exec(box.value.slice(0, box.selectionStart));
              setSuggest(typed ? { prefix: typed[1].toLowerCase(), index: 0 } : null);
            }}
            onPaste={(event) => {
              const files = Array.from(event.clipboardData?.files ?? []);
              if (files.length) {
                event.preventDefault();
                attachments.attach(files);
              }
            }}
            onBlur={() => setSuggest(null)}
            onContextMenu={(event) => openMenu(event, editEntries(event.currentTarget))}
            onKeyDown={(event) => {
              if (matches.length && suggest && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
                event.preventDefault();
                const step = event.key === "ArrowDown" ? 1 : -1;
                setSuggest({ ...suggest, index: (suggest.index + step + matches.length) % matches.length });
              } else if (matches.length && suggest && (event.key === "Enter" || event.key === "Tab")) {
                event.preventDefault();
                const match = matches[suggest.index];
                insert(match.custom ? `:${match.name}: ` : `${match.glyph} `, suggest.prefix.length + 1);
              } else if (event.key === "Escape" && suggest) {
                setSuggest(null);
              } else if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
                event.preventDefault();
                void send();
              } else if (event.key === "Escape" && replying) {
                onCancelReply();
              } else if (event.key === "ArrowUp" && !draft) {
                if (onEditLast()) event.preventDefault();
              }
            }}
          />
          <span class="popover-toggle" ref={pickerToggle}>
            <IconButton icon="mood" label="Emoji" size="md" active={picker} onClick={() => setPicker(!picker)} />
          </span>
          <IconButton icon="send" label={uploading ? "Waiting for attachments" : "Send message"} size="md" onClick={() => void send()} />
        </div>
      </div>
    </>
  );
}
