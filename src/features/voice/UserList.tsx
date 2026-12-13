import { useEffect, useMemo, useState } from "preact/hooks";
import { Avatar, Icon, IconButton, Spinner } from "../../components/ui";
import type { VoiceState } from "../../services/voice/client";
import type { Member } from "../../services/voice/types";
import { groupUsers, lastSeenLabel, type Presence, type UserListEntry } from "../../services/voice/userList";

const GROUPS: { presence: Presence; label: string }[] = [
  { presence: "online", label: "Online" },
  { presence: "away", label: "Away" },
  { presence: "offline", label: "Offline" },
];

/** The avatar's dot for each group. */
const DOT = { online: "online", away: "idle", offline: "offline" } as const;

const ROW = "data-user-row";

/**
 * The User List, beside the chat: everyone the server has seen, online, away
 * and offline, with their role colour. A person's menu opens on click or
 * right-click. One row at a time takes Tab; the arrow keys move between rows.
 */
export function UserList({ state, onLoad, onMemberMenu, onClose }: {
  state: VoiceState;
  /** Fetches the known list into `state.knownMembers`. */
  onLoad: () => Promise<unknown>;
  onMemberMenu: (event: MouseEvent, member: Member, offline?: boolean) => void;
  onClose: () => void;
}) {
  const known = state.knownMembers;
  const connected = state.phase === "connected";
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (known || !connected) return;
    let live = true;
    setFailed(false);
    onLoad().catch(() => { if (live) setFailed(true); });
    return () => { live = false; };
  }, [known === null, connected, attempt]);

  // "Last seen" moves on while the list is open.
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, []);

  const groups = useMemo(() => groupUsers(known, state.members, state.roles), [known, state.members, state.roles]);
  const [current, setCurrent] = useState<number | null>(null);
  const all = [...groups.online, ...groups.away, ...groups.offline];
  // The row that takes Tab: the last one focused while it is listed, else the first.
  const tabbable = all.some((entry) => entry.id === current) ? current : all[0]?.id ?? null;

  const onKeyDown = (event: KeyboardEvent) => {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const rows = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>(`[${ROW}]`)];
    const at = rows.indexOf(document.activeElement as HTMLElement);
    if (at < 0) return;
    event.preventDefault();
    const next = event.key === "Home" ? 0 : event.key === "End" ? rows.length - 1 : Math.min(rows.length - 1, Math.max(0, at + (event.key === "ArrowDown" ? 1 : -1)));
    rows[next].focus();
  };

  const self = state.me?.id;
  return (
    <aside class="details vusers" aria-label="User List">
      <div class="details__head">
        <h2>User List</h2>
        <IconButton icon="close" label="Close the User List" size="md" onClick={onClose} />
      </div>
      <div class="details__scroll vusers__scroll" onKeyDown={onKeyDown}>
        {GROUPS.map(({ presence, label }) => {
          const entries = groups[presence];
          const loading = presence === "offline" && !known;
          if (entries.length === 0 && !loading) return null;
          const heading = `vusers-${presence}`;
          return (
            <section class="vusers__group" key={presence} aria-labelledby={heading}>
              <h3 class="vusers__heading overline" id={heading}>
                {label}{!loading && <span class="vusers__count">{entries.length}</span>}
              </h3>
              {loading
                ? failed
                  ? (
                    <p class="vusers__note">
                      Couldn't load everyone on this server.
                      <button type="button" class="button button--sm button--ghost" onClick={() => setAttempt(attempt + 1)}>Try again</button>
                    </p>
                  )
                  : <Spinner label="Loading people" />
                : (
                  <ul class="vusers__list" aria-labelledby={heading}>
                    {entries.map((entry) => (
                      <UserRow
                        key={entry.id}
                        entry={entry}
                        self={entry.id === self}
                        now={now}
                        tabbable={entry.id === tabbable}
                        onFocus={() => setCurrent(entry.id)}
                        onMenu={(event) => onMemberMenu(event, entry.live ?? entry.member, !entry.live)}
                      />
                    ))}
                  </ul>
                )}
            </section>
          );
        })}
      </div>
    </aside>
  );
}

function UserRow({ entry, self, now, tabbable, onFocus, onMenu }: {
  entry: UserListEntry;
  self: boolean;
  now: number;
  tabbable: boolean;
  onFocus: () => void;
  onMenu: (event: MouseEvent) => void;
}) {
  const { live, presence } = entry;
  const away = presence === "away" ? live?.awayMessage || "Away" : "";
  const seen = presence === "offline" && entry.lastSeen !== null ? lastSeenLabel(entry.lastSeen, now) : "";
  const sub = away || seen;
  const admin = (live ?? entry.member).admin;
  const status = presence === "online" ? "online" : presence === "away" ? `away${live?.awayMessage ? `: ${live.awayMessage}` : ""}` : `offline${seen ? `, ${seen.toLowerCase()}` : ""}`;
  return (
    <li class="vusers__item">
      <button
        type="button"
        class={`vuser vuser--${presence}`}
        tabIndex={tabbable ? 0 : -1}
        title={away || undefined}
        aria-label={`${entry.name}${self ? " (you)" : ""}${admin ? ", Admin" : ""}, ${status}`}
        {...{ [ROW]: "" }}
        onFocus={onFocus}
        onClick={onMenu}
        onContextMenu={onMenu}
      >
        <Avatar name={entry.name} src={live?.avatar} size={32} round presence={DOT[presence]} />
        <span class="vuser__text">
          <span class="vuser__name" style={entry.colour ? { color: entry.colour } : undefined}>{entry.name}{self && " (you)"}</span>
          {sub && <small class="vuser__sub">{sub}</small>}
        </span>
        {admin && <span class="vuser__admin" title="Admin"><Icon name="shield" size={14} /></span>}
      </button>
    </li>
  );
}
