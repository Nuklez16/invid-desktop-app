import { useEffect, useRef, useState } from "preact/hooks";
import { toast, toastError } from "../../components/toast";
import { SpellLayer } from "../../components/spellcheck";
import { Avatar, Icon, IconButton, isAbort } from "../../components/ui";
import type { Session } from "../../services/api/auth";
import { addParticipants, compose, searchRecipients, type Person, type Thread } from "../../services/api/messages";

const MAX_RECIPIENTS = 10;
const MIN_SEARCH = 2;

interface Props {
  session: Session;
  friends: Person[];
  /** People already picked, for a message started from the friends list. */
  to: Person[];
  /** Set when adding people to an existing group instead of starting a conversation. */
  addTo?: Thread;
  existing: (person: Person) => boolean;
  onClose: () => void;
  onDone: (conversationId: string) => void;
}

export function Compose({ session, friends, to, addTo, existing, onClose, onDone }: Props) {
  const [chosen, setChosen] = useState<Person[]>(to);
  const [term, setTerm] = useState("");
  const [found, setFound] = useState<Person[] | null>(null);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  const message = useRef<HTMLTextAreaElement>(null);

  useEffect(() => field.current?.focus(), []);

  const q = term.trim();
  useEffect(() => {
    setFound(null);
    if (q.length < MIN_SEARCH) return undefined;
    const view = new AbortController();
    const timer = setTimeout(() => {
      searchRecipients(session, q, view.signal).then(setFound, (failure) => {
        if (!isAbort(failure)) setFound([]);
      });
    }, 250);
    return () => {
      clearTimeout(timer);
      view.abort();
    };
  }, [q]);

  const members = new Set(addTo?.participants.map((person) => person.id));
  const friendIds = new Set(friends.map((friend) => friend.id));
  const searching = q.length >= MIN_SEARCH;
  const pool = searching ? found ?? [] : friends.filter((friend) => friend.username.toLowerCase().includes(q.toLowerCase()));
  const matches = pool.filter((person) => !members.has(person.id)).slice(0, 12);
  const picked = (person: Person) => chosen.some((item) => item.id === person.id);

  function toggle(person: Person) {
    if (!picked(person) && chosen.length >= MAX_RECIPIENTS) {
      return toast("That's the limit", `A message can go to ${MAX_RECIPIENTS} people.`);
    }
    setChosen(picked(person) ? chosen.filter((item) => item.id !== person.id) : [...chosen, person]);
    setTerm("");
    field.current?.focus();
  }

  function onKey(event: KeyboardEvent) {
    if (event.key === "Enter" && q && matches[0]) {
      event.preventDefault();
      toggle(matches[0]);
    } else if (event.key === "Backspace" && !term && chosen.length) {
      setChosen(chosen.slice(0, -1));
    }
  }

  const group = chosen.length > 1;
  const ready = chosen.length > 0 && (addTo ? true : text.trim().length > 0) && !busy;

  async function submit() {
    if (!chosen.length) return field.current?.focus();
    if (!ready) return;
    setBusy(true);
    const usernames = chosen.map((person) => person.username);
    try {
      if (addTo) {
        const result = await addParticipants(session, addTo.conversationId, usernames);
        toast("People added", result.addedUsernames?.join(", ") ?? "");
        onDone(addTo.conversationId);
      } else {
        const result = await compose(session, usernames, text.trim());
        onDone(result.conversationId);
      }
    } catch (failure) {
      toastError(addTo ? "Couldn't add people" : "Message not sent", failure);
      setBusy(false);
    }
  }

  return (
    <section class="pane compose" aria-label={addTo ? "Add people" : "New message"}>
      <header class="pane__head">
        <Icon name={addTo ? "person_add" : "edit_square"} />
        <span class="pane__title">
          <h2 class="display-title">{addTo ? "Add people" : "New message"}</h2>
          <small>
            {addTo
              ? `Add players to ${addTo.conversationName}.`
              : "Pick one player for a direct message, or several to start a group."}
          </small>
        </span>
        <IconButton icon="close" label="Cancel" size="md" onClick={onClose} />
      </header>
      <div class="pane__scroll">
        <div class="compose__form">
          <div class="field">
            <label for="composeTo">To</label>
            <div class="chips" onClick={() => field.current?.focus()}>
              {chosen.map((person) => (
                <span class="chip" key={person.id}>
                  {person.username}
                  <button type="button" aria-label={`Remove ${person.username}`} onClick={(event) => { event.stopPropagation(); toggle(person); }}>
                    <Icon name="close" size={14} />
                  </button>
                </span>
              ))}
              <input
                id="composeTo"
                ref={field}
                value={term}
                placeholder={chosen.length ? "Add another player" : "Search players by name"}
                autocomplete="off"
                spellcheck={false}
                onInput={(event) => setTerm(event.currentTarget.value)}
                onKeyDown={onKey}
              />
            </div>
          </div>
          <div class="suggestions">
            <p class="overline">{searching ? "Players" : "Friends"}</p>
            {matches.map((person) => (
              <button type="button" key={person.id} class="suggestion" onClick={() => toggle(person)}>
                <Avatar name={person.username} src={person.avatar} size={24} presence={person.presence ?? "offline"} />
                <strong>{person.username}</strong>
                <small>{friendIds.has(person.id) ? "Friend" : ""}</small>
                <Icon name={picked(person) ? "check_circle" : "add_circle"} size={18} class={picked(person) ? "is-accent" : ""} />
              </button>
            ))}
            {matches.length === 0 && (
              <p class="suggestions__note">
                {searching
                  ? found ? "No players match that name." : "Searching…"
                  : friends.length ? "No friends match that name. Keep typing to search all players." : "Type a name to search players."}
              </p>
            )}
          </div>
          {!addTo && chosen.length === 1 && existing(chosen[0]) && (
            <div class="alert alert--info">
              <Icon name="info" />
              <span>
                <strong>You already have a conversation</strong>
                <span>Your message will be added to your conversation with {chosen[0].username}.</span>
              </span>
            </div>
          )}
        </div>
      </div>
      <div class="composer">
        {addTo ? (
          <div class="compose__add">
            <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
            <button type="button" class="button button--primary" disabled={!ready} onClick={submit}>
              <Icon name="person_add" />Add to group
            </button>
          </div>
        ) : (
          <>
            <div class="composer__box">
              <div class="composer__row">
                <textarea
                  ref={message}
                  rows={2}
                  maxLength={4000}
                  placeholder="Write the first message"
                  aria-label="First message"
                  value={text}
                  onInput={(event) => setText(event.currentTarget.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
                      event.preventDefault();
                      void submit();
                    }
                  }}
                />
                <SpellLayer field={message} />
                <button type="button" class="button button--primary button--sm" disabled={!ready} onClick={submit}>
                  <Icon name="send" size={16} />{group ? "Create group" : "Send"}
                </button>
              </div>
            </div>
          </>
        )}
      </div>
    </section>
  );
}
