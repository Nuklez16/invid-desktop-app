// Searching the server's text (community.md section 10): the box in a
// channel's header (Ctrl+F) and the results beside the chat. The server
// can't read messages, so the app pages back through every channel it can
// view and matches what it decrypts; results come in newest first.

import { useEffect, useRef, useState } from "preact/hooks";
import { clockTime } from "../../components/time";
import { Icon, IconButton } from "../../components/ui";
import type { VoiceClient } from "../../services/voice/client";
import type { SearchResult, SearchStatus } from "../../services/voice/search";
import { iso } from "./util";

/** The id of the header's search box, for Ctrl+F. */
export const SEARCH_BOX_ID = "vsearch-box";

/** The search's progress and results, re-rendering as they change. */
export function useSearchStatus(voice: VoiceClient): SearchStatus {
  const [status, setStatus] = useState(voice.search.status);
  useEffect(() => {
    setStatus(voice.search.status);
    return voice.search.subscribe(() => setStatus(voice.search.status));
  }, [voice]);
  return status;
}

const HINTS: { filter: string; hint: string }[] = [
  { filter: "from:", hint: "a person" },
  { filter: "in:", hint: "a channel or thread" },
  { filter: "has:", hint: "image, video, sound, file or link" },
  { filter: "mentions:", hint: "a person or role" },
  { filter: "before:", hint: "a date, such as 2026-12-01" },
  { filter: "after:", hint: "a date, such as 2026-11-01" },
  { filter: "pinned:true", hint: "pinned messages" },
];

/** The search box in a channel's header. Enter searches and opens the results. */
export function SearchBox({ voice, onOpen }: { voice: VoiceClient; onOpen: () => void }) {
  const status = useSearchStatus(voice);
  const [value, setValue] = useState(status.query);
  const [focused, setFocused] = useState(false);
  const box = useRef<HTMLInputElement>(null);

  function run() {
    if (!value.trim()) return;
    onOpen();
    void voice.search.start(value.trim());
  }

  function hint(filter: string) {
    const next = `${value}${value && !value.endsWith(" ") ? " " : ""}${filter}`;
    setValue(next);
    box.current?.focus();
  }

  return (
    <div class={`vsearch${focused ? " is-focused" : ""}`} role="search">
      <Icon name="search" size={16} />
      <input
        ref={box}
        id={SEARCH_BOX_ID}
        type="search"
        placeholder="Search"
        aria-label="Search messages"
        title="Search messages (Ctrl+F)"
        autoComplete="off"
        spellcheck={false}
        value={value}
        onInput={(event) => setValue(event.currentTarget.value)}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            run();
          } else if (event.key === "Escape" && value) {
            event.stopPropagation();
            setValue("");
          }
        }}
      />
      {focused && !value && (
        <ul class="vsearch__hints" aria-label="Search filters">
          {HINTS.map((item) => (
            <li key={item.filter}>
              <button type="button" onMouseDown={(event) => { event.preventDefault(); hint(item.filter); }}>
                <strong>{item.filter}</strong><span>{item.hint}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

const count = (value: number) => value.toLocaleString("en-US");

/** "Searched 1,240 messages in 3 channels". */
export function progressText(status: Pick<SearchStatus, "searched" | "channels">): string {
  return `Searched ${count(status.searched)} ${status.searched === 1 ? "message" : "messages"} in ${count(status.channels)} ${status.channels === 1 ? "channel" : "channels"}`;
}

/** A snippet with its matches marked. */
function Snippet({ snippet }: { snippet: SearchResult["snippet"] }) {
  const parts = [];
  let last = 0;
  for (const [from, to] of snippet.ranges) {
    if (from > last) parts.push(snippet.text.slice(last, from));
    parts.push(<mark key={from}>{snippet.text.slice(from, to)}</mark>);
    last = to;
  }
  parts.push(snippet.text.slice(last));
  return <span class="vresult__text">{parts}</span>;
}

/** The results beside the chat, newest first, with the search's progress and Stop. */
export function SearchPanel({ voice, colourOf, onJump, onClose }: {
  voice: VoiceClient;
  /** A name's colour, undefined for the theme's (nameColour). */
  colourOf: (userId: number) => string | undefined;
  onJump: (result: SearchResult) => void;
  onClose: () => void;
}) {
  const status = useSearchStatus(voice);
  const results = status.results;
  return (
    <aside class="vside" aria-label="Search results">
      <header class="vside__head">
        <Icon name="search" size={18} />
        <strong>{status.query ? `Results for “${status.query}”` : "Search"}</strong>
        <IconButton icon="close" label="Close search" onClick={onClose} />
      </header>
      {status.error && <div class="alert alert--danger vside__alert" role="alert">{status.error}</div>}
      {!status.error && status.query && (
        <div class="vside__progress" role="status" aria-live="polite">
          {status.running && <span class="spinner" aria-hidden="true" />}
          <span>
            {!status.running && <strong>{count(results.length)}{status.capped ? "+" : ""} {results.length === 1 ? "result" : "results"} · </strong>}
            {progressText(status)}{status.stopped ? " · Stopped" : ""}
          </span>
          {status.running && <button type="button" class="button button--sm" onClick={() => voice.search.stop()}><Icon name="stop" size={16} />Stop</button>}
        </div>
      )}
      <div class="vside__list">
        {!status.query && !status.error && (
          <div class="vside__empty">
            <p>Search every channel you can see. Messages are decrypted on this computer and never leave it.</p>
            <ul class="vside__filters">
              {HINTS.map((item) => <li key={item.filter}><code>{item.filter}</code> {item.hint}</li>)}
            </ul>
          </div>
        )}
        {status.query && !status.running && !status.error && results.length === 0 && <p class="vside__empty">No messages match.</p>}
        {results.map((result) => (
          <button type="button" key={`${result.channelId}:${result.id}`} class="vresult" onClick={() => onJump(result)} aria-label={`${result.author.username} in ${placeName(result)}: ${result.snippet.text || "an attachment"}`}>
            <span class="vresult__where">
              <Icon name={result.thread ? "forum" : "tag"} size={14} />{placeName(result)}
              {result.pinned && <Icon name="push_pin" size={14} />}
            </span>
            <span class="vresult__meta">
              <strong style={{ color: colourOf(result.author.id) }}>{result.author.username}</strong>
              <small title={new Date(result.createdAt).toLocaleString()}>{new Date(result.createdAt).toLocaleDateString()} {clockTime(iso(result.createdAt))}</small>
            </span>
            {result.snippet.text
              ? <Snippet snippet={result.snippet} />
              : <span class="vresult__text is-muted">{result.attachments ? `${result.attachments === 1 ? "An attachment" : `${result.attachments} attachments`}` : "Can't be read on this device"}</span>}
          </button>
        ))}
      </div>
    </aside>
  );
}

const placeName = (result: SearchResult) => (result.thread ? `${result.channelName} › ${result.thread.name}` : result.channelName);
