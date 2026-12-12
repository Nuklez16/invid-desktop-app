// Mentions in a voice channel's chat: the picker that opens while `@name` is
// typed in a message box, and the renderer that shows `<@123>`, `<@&role>`,
// `@everyone` and `@here` in a message as named pills.
//
// Self-contained: `useMentionPicker(textareaRef, sources)` listens to the
// textarea itself, so a composer only renders `picker.popover`. Picking puts
// the token in the textarea and fires an `input` event, so a composer that
// keeps its draft in state from onInput sees the change.

import type { ComponentChildren, RefObject } from "preact";
import { createPortal } from "preact/compat";
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { Avatar, Icon } from "../../components/ui";
import {
  mentionLabel, mentionOptions, mentionQueryAt, mentionReasons, tokenizeMentions,
  type MentionOption, type MentionQuery, type MentionResolver, type Mentions, type MentionSelf, type MentionSources, type MentionToken,
} from "../../services/voice/mentions";
import type { MentionMember } from "../../services/voice/mentions";
import type { VoiceClient, VoiceState } from "../../services/voice/client";

export type { MentionMember, MentionOption, MentionRole, MentionSources } from "../../services/voice/mentions";

// The picker

export interface MentionPicker {
  /** Whether the suggestions are showing. */
  open: boolean;
  /** The `@word` being typed, while there is one. */
  query: MentionQuery | null;
  options: MentionOption[];
  /** The highlighted suggestion. */
  active: number;
  /** Inserts a suggestion in place of the `@word`. */
  pick: (index: number) => void;
  /** Hides the suggestions until a new `@` is typed. */
  close: () => void;
  /**
   * The picker's keys (arrows, Tab, Enter, Escape) while it is open. The hook
   * already listens on the textarea before the composer's own handler; call
   * this only for a box it cannot reach. True when the key was used.
   */
  handleKeyDown: (event: KeyboardEvent) => boolean;
  /** Render this anywhere: it places itself above the textarea. */
  popover: ComponentChildren;
}

const NAVIGATION = new Set(["ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown"]);

export function useMentionPicker(textareaRef: RefObject<HTMLTextAreaElement>, sources: MentionSources): MentionPicker {
  const [query, setQuery] = useState<MentionQuery | null>(null);
  const [active, setActive] = useState(0);
  /** Where an `@` was dismissed with Escape: it stays closed until another is typed. */
  const dismissed = useRef<number | null>(null);
  const listId = `vmention-${useId()}`;

  const options = useMemo(() => (query ? mentionOptions(query.text, sources) : []), [query, sources]);
  const open = options.length > 0;

  const live = useRef({ options, active, query });
  live.current = { options, active, query };

  const refresh = useCallback(() => {
    const box = textareaRef.current;
    const found = box && box.selectionStart === box.selectionEnd ? mentionQueryAt(box.value, box.selectionStart) : null;
    if (!found) dismissed.current = null;
    const next = found && found.start !== dismissed.current ? found : null;
    const current = live.current.query;
    if (!next || !current || current.start !== next.start || current.text !== next.text) setActive(0);
    setQuery(next);
  }, [textareaRef]);

  const close = useCallback(() => {
    dismissed.current = live.current.query?.start ?? null;
    setQuery(null);
  }, []);

  const pick = useCallback((index: number) => {
    const box = textareaRef.current;
    const { options: list, query: at } = live.current;
    const option = list[index];
    if (!box || !option || !at) return;
    const after = box.value.slice(at.end);
    box.setRangeText(after.startsWith(" ") ? option.token : `${option.token} `, at.start, at.end, "end");
    if (after.startsWith(" ")) box.setSelectionRange(box.selectionStart + 1, box.selectionStart + 1);
    setQuery(null);
    box.dispatchEvent(new Event("input", { bubbles: true }));
    box.focus();
  }, [textareaRef]);

  const handleKeyDown = useCallback((event: KeyboardEvent) => {
    const { options: list, active: current } = live.current;
    if (!list.length || event.isComposing) return false;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive((current + step + list.length) % list.length);
    } else if ((event.key === "Enter" && !event.shiftKey) || (event.key === "Tab" && !event.shiftKey)) {
      pick(current);
    } else if (event.key === "Escape") {
      close();
    } else {
      return false;
    }
    event.preventDefault();
    event.stopImmediatePropagation();
    return true;
  }, [pick, close]);

  useEffect(() => {
    const box = textareaRef.current;
    if (!box) return undefined;
    const onKeyUp = (event: KeyboardEvent) => { if (NAVIGATION.has(event.key)) refresh(); };
    const onBlur = () => setQuery(null);
    // Capture: at the textarea itself this runs before the composer's own keydown.
    box.addEventListener("keydown", handleKeyDown, { capture: true });
    box.addEventListener("input", refresh);
    box.addEventListener("keyup", onKeyUp);
    box.addEventListener("click", refresh);
    box.addEventListener("blur", onBlur);
    box.setAttribute("aria-autocomplete", "list");
    return () => {
      box.removeEventListener("keydown", handleKeyDown, { capture: true });
      box.removeEventListener("input", refresh);
      box.removeEventListener("keyup", onKeyUp);
      box.removeEventListener("click", refresh);
      box.removeEventListener("blur", onBlur);
    };
  }, [textareaRef, handleKeyDown, refresh]);

  // The textarea says what it controls and which suggestion is highlighted.
  useEffect(() => {
    const box = textareaRef.current;
    if (!box) return;
    box.setAttribute("aria-expanded", String(open));
    if (open) {
      box.setAttribute("aria-controls", listId);
      box.setAttribute("aria-activedescendant", `${listId}-${active}`);
    } else {
      box.removeAttribute("aria-controls");
      box.removeAttribute("aria-activedescendant");
    }
  }, [textareaRef, open, active, listId]);

  const popover = open
    ? <MentionPopover anchor={textareaRef} id={listId} options={options} active={active} onHover={setActive} onPick={pick} />
    : null;

  return { open, query, options, active, pick, close, handleKeyDown, popover };
}

function MentionPopover({ anchor, id, options, active, onHover, onPick }: {
  anchor: RefObject<HTMLTextAreaElement>;
  id: string;
  options: MentionOption[];
  active: number;
  onHover: (index: number) => void;
  onPick: (index: number) => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ left: number; bottom: number; width: number } | null>(null);

  useLayoutEffect(() => {
    const measure = () => {
      const box = anchor.current?.getBoundingClientRect();
      if (box) setPlace({ left: box.left, bottom: window.innerHeight - box.top + 6, width: box.width });
    };
    measure();
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, [anchor]);

  useLayoutEffect(() => {
    list.current?.querySelector(`#${CSS.escape(`${id}-${active}`)}`)?.scrollIntoView({ block: "nearest" });
  }, [id, active]);

  if (!place) return null;
  return createPortal(
    <div
      ref={list}
      id={id}
      class="vmention-picker"
      role="listbox"
      aria-label="Mention suggestions"
      style={{ left: `${place.left}px`, bottom: `${place.bottom}px`, width: `${place.width}px` }}
    >
      {options.map((option, index) => (
        <div
          key={option.token}
          id={`${id}-${index}`}
          role="option"
          aria-selected={index === active}
          class={`vmention-picker__item${index === active ? " is-active" : ""}`}
          // Keeps the focus in the textarea, so it does not blur and close.
          onMouseDown={(event) => event.preventDefault()}
          onMouseEnter={() => onHover(index)}
          onClick={() => onPick(index)}
        >
          <OptionView option={option} />
        </div>
      ))}
    </div>,
    document.body,
  );
}

function OptionView({ option }: { option: MentionOption }) {
  switch (option.kind) {
    case "user":
      return (
        <>
          <Avatar name={option.member.name} src={option.member.avatar ?? null} size={24} round />
          <span class="vmention-picker__name" style={option.member.colour ? { color: option.member.colour } : undefined}>{option.member.name}</span>
        </>
      );
    case "role":
      return (
        <>
          <span class="vmention-picker__mark" style={option.role.colour ? { color: option.role.colour } : undefined}>@</span>
          <span class="vmention-picker__name" style={option.role.colour ? { color: option.role.colour } : undefined}>{option.role.name}</span>
          <small>Role</small>
        </>
      );
    default:
      return (
        <>
          <span class="vmention-picker__mark"><Icon name={option.kind === "everyone" ? "groups" : "campaign"} size={16} /></span>
          <span class="vmention-picker__name">@{option.kind}</span>
          <small>{option.kind === "everyone" ? "Everyone who can see this channel" : "Everyone here who is connected"}</small>
        </>
      );
  }
}

// What a voice server's state offers mentions

/** Names for `<@id>` and `<@&role>`: people online, then authors of loaded messages; roles with their colours. */
export function useMentionResolver(state: VoiceState): MentionResolver {
  return useMemo(() => {
    const people = new Map<number, string>();
    for (const text of Object.values(state.text)) for (const message of text.messages) people.set(message.author.id, message.author.username);
    for (const member of state.members) people.set(member.id, member.username);
    const roles = new Map(state.roles.map((role) => [role.id, role]));
    return {
      user: (id) => {
        const name = people.get(id);
        return name === undefined ? undefined : { name };
      },
      role: (id) => {
        const role = roles.get(id);
        return role ? { name: role.name, colour: role.colour ?? undefined } : undefined;
      },
    };
  }, [state.members, state.roles, state.text]);
}

/**
 * Who the @ picker offers in a channel or thread: people online, and those
 * who wrote in it; the server's roles; @everyone and @here with
 * `text.mentionEveryone` in its channel.
 */
export function useMentionSources(voice: VoiceClient, state: VoiceState, channelId: string, parentId: string): MentionSources {
  const canMentionEveryone = voice.canIn(parentId, "text.mentionEveryone");
  const messages = state.text[channelId]?.messages;
  return useMemo(() => {
    const people = new Map<number, MentionMember>();
    for (const message of messages ?? []) people.set(message.author.id, { id: message.author.id, name: message.author.username, avatar: message.author.avatar });
    for (const member of state.members) people.set(member.id, { id: member.id, name: member.username, avatar: member.avatar });
    return {
      members: [...people.values()],
      roles: state.roles.map((role) => ({ id: role.id, name: role.name, colour: role.colour ?? undefined, mentionable: role.mentionable })),
      canMentionEveryone,
    };
  }, [state.members, state.roles, messages, canMentionEveryone]);
}

// Showing mentions in a message

/** Put this class on a message row that mentions you, for its highlight. */
export const MENTION_LINE_CLASS = "vmention-line";

/**
 * A message body with its mentions as named pills; ids the resolver does not
 * know show as "@unknown". When it mentions you, the body gets the highlight
 * class `vmention-body--me` (and the row should get MENTION_LINE_CLASS).
 */
export function MentionText({ body, resolve, me, connected = true, mentions, highlight, renderText, onMentionClick }: {
  body: string;
  resolve: MentionResolver;
  /** Who is reading, for the pills that are you and the highlight. */
  me?: MentionSelf;
  connected?: boolean;
  /**
   * The message's trusted mentions (sealed and matching the metadata). When
   * given, the highlight follows them rather than the body's tokens.
   */
  mentions?: Mentions | null;
  /** Sets the highlight outright. */
  highlight?: boolean;
  /** Renders the text between mentions, such as RichText for emoji. Plain text when unset. */
  renderText?: (text: string, index: number) => ComponentChildren;
  onMentionClick?: (token: Exclude<MentionToken, { type: "text" }>, element: HTMLElement) => void;
}) {
  const tokens = useMemo(() => tokenizeMentions(body, resolve), [body, resolve]);
  const mine = (token: MentionToken) => Boolean(me) && (
    (token.type === "user" && token.id === me!.id)
    || (token.type === "role" && me!.roleIds.includes(token.id))
    || token.type === "everyone"
    || (token.type === "here" && connected)
  );
  const mentioned = highlight ?? (me
    ? (mentions !== undefined ? mentionReasons(mentions, me, connected).length > 0 : tokens.some(mine))
    : false);

  return (
    <span class={`vmention-body${mentioned ? " vmention-body--me" : ""}`}>
      {tokens.map((token, index) => {
        if (token.type === "text") return renderText ? <span key={index}>{renderText(token.text, index)}</span> : token.text;
        const colour = (token.type === "user" || token.type === "role") ? token.colour : undefined;
        const kind = token.type === "unknown" ? "unknown" : token.type;
        const classes = `vmention vmention--${kind}${mine(token) ? " vmention--me" : ""}`;
        const label = mentionLabel(token);
        const style = colour ? { color: colour, background: `color-mix(in srgb, ${colour} 16%, transparent)` } : undefined;
        return onMentionClick && token.type !== "unknown"
          ? <button key={index} type="button" class={classes} style={style} title={token.raw} onClick={(event) => onMentionClick(token, event.currentTarget)}>{label}</button>
          : <span key={index} class={classes} style={style}>{label}</span>;
      })}
    </span>
  );
}
