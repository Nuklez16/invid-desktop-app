import { useState } from "preact/hooks";
import { openSite, profilePath } from "../../app/native";
import { openMenu } from "../../components/contextMenu";
import { toast, toastError } from "../../components/toast";
import { Avatar, Icon, IconButton } from "../../components/ui";
import type { Session } from "../../services/api/auth";
import type { Person } from "../../services/api/messages";
import { answerFriendRequest, type FriendRequest } from "../../services/api/social";

type Tab = "online" | "all" | "pending";

interface Props {
  session: Session;
  friends: Person[];
  requests: FriendRequest[];
  onMessage: (people: Person[]) => void;
  onChanged: () => void;
}

const isOnline = (person: Person) => Boolean(person.presence && person.presence !== "offline");
const status = (person: Person) =>
  person.presence === "online" ? "Online" : person.presence === "idle" ? "Idle" : person.lastSeen || "Offline";

export function Friends({ session, friends, requests, onMessage, onChanged }: Props) {
  const [tab, setTab] = useState<Tab>("online");
  const [term, setTerm] = useState("");
  const [selected, setSelected] = useState<number[]>([]);
  const [answered, setAnswered] = useState<number[]>([]);

  const q = term.trim().toLowerCase();
  const matches = (person: Person) => !q || person.username.toLowerCase().includes(q);
  const visible = friends.filter(matches);
  const online = visible.filter(isOnline);
  const offline = tab === "all" ? visible.filter((friend) => !isOnline(friend)) : [];
  const unanswered = requests.filter((request) => !answered.includes(request.id));
  const pending = unanswered.filter(matches);
  const picked = friends.filter((friend) => selected.includes(friend.id));

  async function answer(request: FriendRequest, accept: boolean) {
    setAnswered((ids) => [...ids, request.id]);
    try {
      await answerFriendRequest(session, request, accept);
      if (accept) toast("Friend added", `${request.username} is now on your friends list.`);
      onChanged();
    } catch (failure) {
      setAnswered((ids) => ids.filter((id) => id !== request.id));
      toastError("Couldn't answer the request", failure);
    }
  }

  const row = (friend: Person) => {
    const on = selected.includes(friend.id);
    return (
      <div
        class={`friend${on ? " is-selected" : ""}${isOnline(friend) ? "" : " is-offline"}`}
        key={friend.id}
        onContextMenu={(event) => openMenu(event, [
          { icon: "chat", label: "Message", run: () => onMessage([friend]) },
          { icon: "person", label: "View profile", run: () => openSite(profilePath(friend.id)) },
          "rule",
          { icon: on ? "close" : "group_add", label: on ? "Deselect" : "Select for a group", run: () => setSelected(on ? selected.filter((id) => id !== friend.id) : [...selected, friend.id]) },
        ])}
      >
        <label class="check" title={`${on ? "Deselect" : "Select"} ${friend.username}`}>
          <input
            type="checkbox"
            checked={on}
            aria-label={`Select ${friend.username}`}
            onChange={() => setSelected(on ? selected.filter((id) => id !== friend.id) : [...selected, friend.id])}
          />
          <span class="check__box"><Icon name="check" size={14} /></span>
        </label>
        <Avatar name={friend.username} src={friend.avatar} size={40} presence={friend.presence ?? "offline"} />
        <span class="friend__text"><strong>{friend.username}</strong><small>{status(friend)}</small></span>
        <button type="button" class="button button--sm" aria-label={`Message ${friend.username}`} onClick={() => onMessage([friend])}>
          <Icon name="chat_bubble" size={16} />Message
        </button>
        <IconButton icon="person" label="View profile" iconSize={18} onClick={() => openSite(profilePath(friend.id))} />
      </div>
    );
  };

  const nothing = tab === "pending" ? pending.length === 0 : online.length + offline.length === 0;

  return (
    <section class="pane" aria-label="Friends">
      <header class="pane__head">
        <h2 class="display-title pane__heading"><Icon name="group" />Friends</h2>
        <span class="pane__rule" />
        <div class="tabs" role="tablist" aria-label="Filter friends">
          {(["online", "all", "pending"] as Tab[]).map((key) => (
            <button
              type="button"
              key={key}
              role="tab"
              aria-selected={tab === key}
              class={tab === key ? "is-active" : ""}
              onClick={() => { setTab(key); setSelected([]); }}
            >
              {key[0].toUpperCase() + key.slice(1)}
              {key === "pending" && unanswered.length > 0 && <span class="count">{unanswered.length}</span>}
            </button>
          ))}
        </div>
        <span class="pane__grow" />
        <label class="search pane__search">
          <Icon name="search" />
          <input type="search" class="input" placeholder="Search friends" aria-label="Search friends" value={term} onInput={(event) => setTerm(event.currentTarget.value)} />
        </label>
      </header>
      <div class="pane__scroll">
        {tab === "pending" ? pending.length > 0 && (
          <>
            <p class="friends__label overline">Incoming requests — {pending.length}</p>
            {pending.map((request) => (
              <div
                class="friend"
                key={request.id}
                onContextMenu={(event) => openMenu(event, [
                  { icon: "check", label: "Accept", run: () => answer(request, true) },
                  { icon: "close", label: "Decline", run: () => answer(request, false) },
                  "rule",
                  { icon: "person", label: "View profile", run: () => openSite(profilePath(request.id)) },
                ])}
              >
                <Avatar name={request.username} src={request.avatar} size={40} presence={request.presence ?? "offline"} />
                <span class="friend__text"><strong>{request.username}</strong><small>Wants to be friends · {request.requestSent}</small></span>
                <button type="button" class="button button--ghost button--sm" onClick={() => answer(request, false)}>Decline</button>
                <button type="button" class="button button--primary button--sm" onClick={() => answer(request, true)}>
                  <Icon name="check" size={16} />Accept
                </button>
              </div>
            ))}
          </>
        ) : (
          <>
            {online.length > 0 && <p class="friends__label overline">Online — {online.length}</p>}
            {online.map(row)}
            {offline.length > 0 && <p class="friends__label overline">Offline — {offline.length}</p>}
            {offline.map(row)}
          </>
        )}
        {nothing && (
          <div class="empty empty--large">
            <Icon name="person_search" size={40} />
            <p class="display-title">
              {q ? "No friends match" : tab === "pending" ? "No pending requests" : tab === "online" ? "No friends online" : "No friends yet"}
            </p>
            <p class="empty__sub">
              {q ? "Try a different name." : tab === "online" && friends.length ? "Check the All tab for everyone on your list." : "Friend requests and friends from invid.au appear here."}
            </p>
          </div>
        )}
      </div>
      {picked.length > 0 && tab !== "pending" && (
        <div class="friends__bar">
          <span>{picked.length} selected</span>
          <button type="button" class="button button--ghost" onClick={() => setSelected([])}>Clear</button>
          <button type="button" class="button button--primary" onClick={() => onMessage(picked)}>
            <Icon name={picked.length > 1 ? "group_add" : "chat_bubble"} />{picked.length > 1 ? "Start group" : "Message"}
          </button>
        </div>
      )}
    </section>
  );
}
