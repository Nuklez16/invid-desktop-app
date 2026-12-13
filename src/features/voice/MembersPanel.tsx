import { useEffect, useMemo, useState } from "preact/hooks";
import { Avatar, Icon, IconButton, Spinner } from "../../components/ui";
import type { VoiceState } from "../../services/voice/client";
import { rolesOf } from "../../services/voice/permissions";
import { loadVoicePrefs, saveVoicePrefs } from "../../services/voice/prefs";
import type { Member, Role } from "../../services/voice/types";
import {
  groupUsers,
  lastSeenLabel,
  memberSections,
  memberSummary,
  type MemberGrouping,
  type MemberSection,
  type UserListEntry,
} from "../../services/voice/userList";

const GROUPINGS: { id: MemberGrouping; label: string }[] = [
  { id: "status", label: "Status" },
  { id: "role", label: "Role" },
];

/** The avatar's dot for each presence. */
const DOT = { online: "online", away: "idle", offline: "offline" } as const;

const ROW = "data-member-row";

/**
 * The Members panel, beside the chat: everyone the server has seen, online,
 * idle and offline, searchable and grouped by presence or by highest role.
 * A person's menu opens on click or right-click. One row at a time takes
 * Tab; the arrow keys move between rows.
 */
export function MembersPanel({ state, onLoad, onMemberMenu, onClose }: {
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

  // "Last seen" moves on while the panel is open.
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, []);

  const [query, setQuery] = useState("");
  const [grouping, setGrouping] = useState<MemberGrouping>(() => loadVoicePrefs().membersGroup);
  const pickGrouping = (next: MemberGrouping) => {
    setGrouping(next);
    saveVoicePrefs({ ...loadVoicePrefs(), membersGroup: next });
  };

  const groups = useMemo(() => groupUsers(known, state.members, state.roles), [known, state.members, state.roles]);
  const sections = useMemo(() => memberSections(groups, state.roles, grouping, query), [groups, state.roles, grouping, query]);
  const [current, setCurrent] = useState<number | null>(null);
  const all = sections.flatMap((section) => section.entries);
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
  const loading = !known;
  const searching = query.trim() !== "";
  const loadingNote = loading && (failed
    ? (
      <p class="vmembers__note">
        Couldn't load everyone on this server.
        <button type="button" class="button button--sm button--ghost" onClick={() => setAttempt(attempt + 1)}>Try again</button>
      </p>
    )
    : <Spinner label="Loading members" />);
  return (
    <aside class="details vmembers" aria-label="Members">
      <div class="details__head vmembers__head">
        <h2>Members</h2>
        <small class="vmembers__summary">{memberSummary(groups, !loading)}</small>
        <IconButton icon="close" label="Close members" size="md" onClick={onClose} />
      </div>
      <div class="vmembers__tools">
        <label class="search vmembers__search">
          <Icon name="search" size={16} />
          <input
            type="search"
            class="input"
            placeholder="Search members"
            aria-label="Search members"
            value={query}
            onInput={(event) => setQuery(event.currentTarget.value)}
          />
        </label>
        <div class="vsegmented vmembers__grouping" role="group" aria-label="Group members by">
          {GROUPINGS.map(({ id, label }) => (
            <button type="button" key={id} aria-pressed={grouping === id} onClick={() => pickGrouping(id)}>{label}</button>
          ))}
        </div>
      </div>
      <div class="details__scroll vmembers__scroll" onKeyDown={onKeyDown}>
        {sections.length === 0 && (!loading || searching) && <p class="vmembers__empty">{searching ? "No members match." : "Nobody here yet."}</p>}
        {sections.map((section) => (
          <MemberGroup
            key={section.key}
            section={section}
            roles={state.roles}
            channels={state.channels}
            self={self}
            now={now}
            showRoles={grouping === "status"}
            tabbable={tabbable}
            onFocus={setCurrent}
            onMenu={(event, entry) => onMemberMenu(event, entry.live ?? entry.member, !entry.live)}
          />
        ))}
        {loadingNote && (grouping === "status" && !sections.some((section) => section.key === "offline")
          ? (
            <section class="vmembers__group" aria-labelledby="vmembers-offline-loading">
              <h3 class="vmembers__heading" id="vmembers-offline-loading"><span class="vmembers__dot is-offline" aria-hidden="true" />Offline</h3>
              {loadingNote}
            </section>
          )
          : <div class="vmembers__loading">{loadingNote}</div>)}
      </div>
    </aside>
  );
}

function MemberGroup({ section, roles, channels, self, now, showRoles, tabbable, onFocus, onMenu }: {
  section: MemberSection;
  roles: readonly Role[];
  channels: VoiceState["channels"];
  self: number | undefined;
  now: number;
  showRoles: boolean;
  tabbable: number | null;
  onFocus: (id: number) => void;
  onMenu: (event: MouseEvent, entry: UserListEntry) => void;
}) {
  const heading = `vmembers-${section.key}`;
  return (
    <section class="vmembers__group" aria-labelledby={heading}>
      <h3 class="vmembers__heading" id={heading}>
        <span
          class={`vmembers__dot${section.presence ? ` is-${section.presence}` : ""}`}
          style={section.colour ? { background: section.colour } : undefined}
          aria-hidden="true"
        />
        {section.label} — {section.entries.length}
      </h3>
      <ul class="vmembers__list" aria-labelledby={heading}>
        {section.entries.map((entry) => (
          <MemberRow
            key={entry.id}
            entry={entry}
            roles={roles}
            channels={channels}
            self={entry.id === self}
            now={now}
            showRoles={showRoles}
            tabbable={entry.id === tabbable}
            onFocus={() => onFocus(entry.id)}
            onMenu={(event) => onMenu(event, entry)}
          />
        ))}
      </ul>
    </section>
  );
}

/** What a row says under the name, with its icon: where they are, why they're away, or when they were last here. */
function detailOf(entry: UserListEntry, channels: VoiceState["channels"], now: number): { text: string; icon?: string; tone?: "voice" | "away" } {
  const { live, presence } = entry;
  if (presence === "offline") return { text: entry.lastSeen !== null ? lastSeenLabel(entry.lastSeen, now) : "Offline" };
  if (presence === "away") return { text: live?.awayMessage ? `Away: ${live.awayMessage}` : "Away", icon: "schedule", tone: "away" };
  if (live?.channelId) {
    const channel = channels.find((item) => item.id === live.channelId);
    return { text: channel ? `In ${channel.name}` : "In a channel you can't see", icon: "volume_up", tone: "voice" };
  }
  return { text: "Online, not in a channel" };
}

function MemberRow({ entry, roles, channels, self, now, showRoles, tabbable, onFocus, onMenu }: {
  entry: UserListEntry;
  roles: readonly Role[];
  channels: VoiceState["channels"];
  self: boolean;
  now: number;
  showRoles: boolean;
  tabbable: boolean;
  onFocus: () => void;
  onMenu: (event: MouseEvent) => void;
}) {
  const { live, presence } = entry;
  const person = live ?? entry.member;
  const held = rolesOf(roles, person);
  const admin = person.admin;
  const detail = detailOf(entry, channels, now);
  const status = presence === "online" ? "online" : presence === "away" ? "idle" : "offline";
  const label = [
    `${entry.name}${self ? " (you)" : ""}`,
    admin ? "Admin" : null,
    status,
    detail.text,
    held.length ? held.map((role) => role.name).join(", ") : null,
  ].filter(Boolean).join(", ");
  const [top, ...more] = held;
  return (
    <li class="vmembers__item">
      <button
        type="button"
        class={`vmrow vmrow--${presence}`}
        tabIndex={tabbable ? 0 : -1}
        title={presence === "away" ? detail.text : undefined}
        aria-label={label}
        aria-haspopup="menu"
        {...{ [ROW]: "" }}
        onFocus={onFocus}
        onClick={onMenu}
        onContextMenu={onMenu}
      >
        <Avatar name={entry.name} src={live?.avatar} size={32} round presence={DOT[presence]} />
        <span class="vmrow__text">
          <span class="vmrow__line">
            <span class="vmrow__name" style={entry.colour ? { color: entry.colour } : undefined}>{entry.name}{self && " (you)"}</span>
            {admin && <span class="vmrow__admin" title="Admin"><Icon name="shield" size={14} /></span>}
          </span>
          <small class="vmrow__detail">
            {detail.icon && <Icon name={detail.icon} size={14} class={`vmrow__detail-icon is-${detail.tone}`} />}
            <span>{detail.text}</span>
          </small>
        </span>
        {showRoles && top && (
          <span class="vmrow__roles" aria-hidden="true">
            <span class="vmrow__role" title={top.name}>
              <span class="vmrow__role-dot" style={top.colour ? { background: top.colour } : undefined} />
              <span class="vmrow__role-name">{top.name}</span>
            </span>
            {more.length > 0 && <span class="vmrow__role vmrow__role--more" title={more.map((role) => role.name).join(", ")}>+{more.length}</span>}
          </span>
        )}
      </button>
    </li>
  );
}
