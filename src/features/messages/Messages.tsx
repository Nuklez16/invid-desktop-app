import { useEffect, useRef, useState } from "preact/hooks";
import { canQuit, openAtSignIn, openSite, profilePath, requestQuit } from "../../app/native";
import type { Prefs } from "../../app/prefs";
import { ConfirmDialog, type Confirm } from "../../components/confirm";
import { openMenu } from "../../components/contextMenu";
import { shortTime } from "../../components/time";
import { toast, toastError } from "../../components/toast";
import { Avatar, Dialog, EmptyState, errorMessage, Icon, IconButton, isAbort, useDismiss } from "../../components/ui";
import type { Session } from "../../services/api/auth";
import {
  leaveConversation,
  listConversations,
  markRead,
  setThreadState,
  type Conversation,
  type Filter,
  type Person,
  type Thread,
  type ThreadState,
} from "../../services/api/messages";
import { listFriendRequests, listFriends, type FriendRequest } from "../../services/api/social";
import type { VoiceClient } from "../../services/voice/client";
import { Friends } from "../friends/Friends";
import { VoiceBar } from "../voice/VoiceBar";
import { voiceSupported } from "../voice/Connections";
import { useVoiceUi } from "../voice/useVoiceUi";
import { VoiceMain } from "../voice/VoiceMain";
import { VoiceSidebar } from "../voice/VoiceSidebar";
import { Compose } from "./Compose";
import { ThreadView } from "./Thread";

const LIST_POLL_MS = 15_000;
/** Whether the conversation details panel was last left open or closed. */
const DETAILS_KEY = "invid.details";
const FRIENDS_POLL_MS = 60_000;

const FILTERS: [Filter, string][] = [["all", "All"], ["unread", "Unread"], ["groups", "Groups"], ["archived", "Archived"]];
const EMPTY = {
  all: { icon: "forum", title: "No conversations yet", sub: "Start one with the New message button." },
  unread: { icon: "mark_chat_read", title: "You're all caught up", sub: "No unread messages." },
  groups: { icon: "groups", title: "No group conversations", sub: "Add more than one person when you start a message." },
  archived: { icon: "inventory_2", title: "Nothing archived", sub: "Archived conversations come back when someone replies." },
  search: { icon: "search_off", title: "No matches", sub: "Try a different name or message." },
};

type View =
  | { kind: "messages" }
  | { kind: "friends" }
  | { kind: "voice" }
  | { kind: "compose"; to: Person[]; addTo?: Thread };

interface Props {
  session: Session;
  hidden: boolean;
  /** Bumped when the brand or the inbox button in the title bar is pressed. */
  home: number;
  /** The voice server connection, and a counter bumped to show the server. */
  voice: VoiceClient;
  voiceOpen: number;
  /** Told which mode is on screen, for the title bar. */
  onMode: (mode: "messages" | "voice") => void;
  prefs: Prefs;
  onPrefs: (prefs: Prefs) => void;
  onReady: () => void;
  onUnreadChanged: () => void;
  onSignOut: () => void;
}

export function Messages({ session, hidden, home, voice, voiceOpen, onMode, prefs, onPrefs, onReady, onUnreadChanged, onSignOut }: Props) {
  const me = session.user;
  const [view, setView] = useState<View>({ kind: "messages" });
  const [filter, setFilter] = useState<Filter>("all");
  const [search, setSearch] = useState("");
  const [q, setQ] = useState("");
  const [rows, setRows] = useState<Conversation[] | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [listError, setListError] = useState("");
  const [unreadThreads, setUnreadThreads] = useState(0);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [friends, setFriends] = useState<Person[]>([]);
  const [requests, setRequests] = useState<FriendRequest[]>([]);
  const [detailsOpen, setDetailsOpen] = useState(() => localStorage.getItem(DETAILS_KEY) !== "closed");
  const toggleDetails = (open: boolean) => {
    setDetailsOpen(open);
    localStorage.setItem(DETAILS_KEY, open ? "open" : "closed");
  };
  const [filterMenu, setFilterMenu] = useState(false);
  const [accountMenu, setAccountMenu] = useState(false);
  const [settings, setSettings] = useState(false);
  const [atSignIn, setAtSignIn] = useState(false);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  useEffect(() => {
    if (settings && openAtSignIn.available) void openAtSignIn.get().then(setAtSignIn, () => undefined);
  }, [settings]);
  const drafts = useRef(new Map<string, string>());
  const unreadAtOpen = useRef(0);
  const query = useRef({ filter, q, pages: 1 });
  const listRun = useRef<AbortController | undefined>(undefined);
  const peopleRun = useRef(new AbortController());
  const filterRoot = useRef<HTMLDivElement>(null);
  const accountRoot = useRef<HTMLDivElement>(null);
  useDismiss(filterMenu, () => setFilterMenu(false), filterRoot);
  useDismiss(accountMenu, () => setAccountMenu(false), accountRoot);

  async function loadList(pages = query.current.pages) {
    listRun.current?.abort();
    const run = (listRun.current = new AbortController());
    const { filter: wanted, q: term } = query.current;
    try {
      const found: Conversation[] = [];
      let more = false;
      for (let page = 1; page <= pages; page += 1) {
        const data = await listConversations(session, wanted, term, page, run.signal);
        found.push(...data.conversations);
        more = Boolean(data.hasMore);
        if (!more) break;
      }
      query.current.pages = pages;
      setRows(found);
      setHasMore(more);
      setListError("");
      if (wanted === "all" && !term) setUnreadThreads(found.filter((row) => row.unreadCount > 0).length);
    } catch (failure) {
      if (isAbort(failure) || run.signal.aborted) return;
      setListError(errorMessage(failure));
    }
    onReady();
  }

  function loadPeople() {
    const { signal } = peopleRun.current;
    listFriends(session, signal).then(setFriends, () => undefined);
    listFriendRequests(session, signal).then(setRequests, () => undefined);
  }

  useEffect(() => {
    query.current = { filter, q, pages: 1 };
    void loadList(1);
  }, [filter, q]);

  useEffect(() => {
    const timer = setTimeout(() => setQ(search.trim()), 250);
    return () => clearTimeout(timer);
  }, [search]);

  useEffect(() => {
    peopleRun.current = new AbortController();
    loadPeople();
    const timers = [
      setInterval(() => { if (!document.hidden) void loadList(); }, LIST_POLL_MS),
      setInterval(loadPeople, FRIENDS_POLL_MS),
    ];
    return () => {
      timers.forEach(clearInterval);
      listRun.current?.abort();
      peopleRun.current.abort();
    };
  }, []);

  useEffect(() => {
    if (!home) return;
    setView({ kind: "messages" });
    setFilter("all");
    setSearch("");
  }, [home]);

  // Messages and Voice are the two modes; everything but the voice view is Messages.
  const voiceUi = useVoiceUi(voice);
  const voiceMode = view.kind === "voice";
  const openVoice = () => {
    voiceUi.showConnected();
    setView({ kind: "voice" });
  };
  useEffect(() => {
    if (voiceOpen) openVoice();
  }, [voiceOpen]);
  useEffect(() => onMode(voiceMode ? "voice" : "messages"), [voiceMode]);
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || hidden) return;
      if (event.key === "1") {
        event.preventDefault();
        setView((current) => (current.kind === "voice" ? { kind: "messages" } : current));
      } else if (event.key === "2" && voiceSupported) {
        event.preventDefault();
        openVoice();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  function changed() {
    void loadList();
    onUnreadChanged();
  }

  function open(id: string) {
    unreadAtOpen.current = rows?.find((row) => row.conversationId === id)?.unreadCount ?? 0;
    setActiveId(id);
    setView({ kind: "messages" });
    setRows((current) => current && current.map((row) => (row.conversationId === id ? { ...row, unreadCount: 0, hasMention: false } : row)));
  }

  function started(id: string) {
    setFilter("all");
    setSearch("");
    open(id);
    changed();
  }

  /** A friend's existing direct conversation, or a new message addressed to them. */
  function message(people: Person[]) {
    const direct = people.length === 1 && rows?.find((row) =>
      row.conversationType !== "group" && row.primaryParticipant?.id === people[0].id);
    if (direct) open(direct.conversationId);
    else setView({ kind: "compose", to: people });
  }

  const patchRow = (id: string, change: Partial<Conversation>) =>
    setRows((current) => current && current.map((row) => (row.conversationId === id ? { ...row, ...change } : row)));

  async function rowState(row: Conversation, action: ThreadState, change: Partial<Conversation>, done?: [string, string]) {
    try {
      await setThreadState(session, row.conversationId, action);
      patchRow(row.conversationId, change);
      changed();
      if (done) toast(...done);
    } catch (failure) {
      toastError("Couldn't update the conversation", failure);
    }
  }

  function rowMenu(event: MouseEvent, row: Conversation) {
    const id = row.conversationId;
    const group = row.conversationType === "group";
    const other = row.primaryParticipant;
    const unread = row.unreadCount > 0 && !(id === activeId && view.kind === "messages");
    openMenu(event, [
      { icon: "chat", label: "Open conversation", run: () => open(id) },
      unread && {
        icon: "mark_chat_read",
        label: "Mark as read",
        run: () => markRead(session, id, row.lastMessageId).then(() => { patchRow(id, { unreadCount: 0, hasMention: false }); changed(); }, (failure) => toastError("Couldn't mark it as read", failure)),
      },
      "rule",
      { icon: "push_pin", label: row.isPinned ? "Unpin" : "Pin", run: () => rowState(row, row.isPinned ? "unpin" : "pin", { isPinned: !row.isPinned }) },
      {
        icon: row.isMuted ? "notifications" : "notifications_off",
        label: row.isMuted ? "Unmute" : "Mute",
        run: () => rowState(row, row.isMuted ? "unmute" : "mute", { isMuted: !row.isMuted }),
      },
      {
        icon: "inventory_2",
        label: row.isArchived ? "Move to inbox" : "Archive",
        run: () => row.isArchived
          ? rowState(row, "unarchive", { isArchived: false }, ["Moved to inbox", ""])
          : rowState(row, "archive", { isArchived: true }, ["Conversation archived", "It comes back when someone replies."]),
      },
      "rule",
      !group && other && other.username !== "Deleted User" && { icon: "person", label: "View profile", run: () => openSite(profilePath(other.id)) },
      group && {
        icon: "logout",
        label: "Leave conversation",
        danger: true,
        run: () => setConfirm({
          title: "Leave this conversation?",
          body: "You will stop receiving messages from this group.",
          label: "Leave",
          run: () => leaveConversation(session, id).then(() => {
            if (activeId === id) setActiveId(null);
            changed();
          }),
        }),
      },
    ]);
  }

  const sorted = [...(rows ?? [])].sort((a, b) => Number(b.isPinned) - Number(a.isPinned));
  const anyPinned = sorted.some((row) => row.isPinned);
  const firstRest = sorted.findIndex((row) => !row.isPinned);
  const active = rows?.find((row) => row.conversationId === activeId);
  const online = friends.filter((friend) => friend.presence && friend.presence !== "offline").length;
  const myAvatar = rows?.flatMap((row) => row.participants).find((person) => person.id === me.id)?.avatar;
  const empty = EMPTY[q ? "search" : filter];

  return (
    <div class="workspace" hidden={hidden}>
      <aside class="sidebar" aria-label={voiceMode ? "Voice server" : "Conversations"}>
        {voiceMode && <VoiceSidebar ui={voiceUi} />}
        <div class="sidebar__top" hidden={voiceMode}>
          <div class="sidebar__search">
            <label class="search">
              <Icon name="search" />
              <input
                type="search"
                class="input"
                placeholder="Search conversations"
                aria-label="Search conversations"
                value={search}
                onInput={(event) => setSearch(event.currentTarget.value)}
              />
            </label>
            <button type="button" class="button button--primary button--square" aria-label="New message" title="New message" onClick={() => setView({ kind: "compose", to: [] })}>
              <Icon name="edit_square" />
            </button>
          </div>
          <nav aria-label="Inbox sections">
            <button
              type="button"
              class={`section-link${view.kind === "friends" ? " is-active" : ""}`}
              aria-current={view.kind === "friends" ? "page" : undefined}
              onClick={() => setView({ kind: "friends" })}
            >
              <Icon name="group" size={18} fill />
              <span>Friends</span>
              {requests.length > 0 && <span class="count">{requests.length}</span>}
              <small>{online} online</small>
            </button>
          </nav>
        </div>

        <div class="sidebar__bar" ref={filterRoot} hidden={voiceMode}>
          <span class="overline">Messages</span>
          <button
            type="button"
            class={`filter${filter !== "all" || filterMenu ? " is-active" : ""}`}
            aria-haspopup="listbox"
            aria-expanded={filterMenu}
            onClick={() => setFilterMenu(!filterMenu)}
          >
            <Icon name="filter_list" size={16} />
            {FILTERS.find(([key]) => key === filter)![1]}
            <Icon name="expand_more" size={18} />
          </button>
          {filterMenu && (
            <div class="popover menu sidebar__filters" role="listbox" aria-label="Filter conversations">
              {FILTERS.map(([key, label]) => (
                <button
                  type="button"
                  key={key}
                  role="option"
                  aria-selected={filter === key}
                  class={`menu__item menu__item--sm${filter === key ? " is-active" : ""}`}
                  onClick={() => { setFilter(key); setFilterMenu(false); setView({ kind: "messages" }); }}
                >
                  <span>{label}</span>
                  {key === "unread" && unreadThreads > 0 && <small>{unreadThreads}</small>}
                  {filter === key && <Icon name="check" size={16} class="is-accent" />}
                </button>
              ))}
            </div>
          )}
        </div>

        <div class="sidebar__list" hidden={voiceMode}>
          {listError && !rows?.length && (
            <div class="empty">
              <Icon name="error" size={32} />
              <p class="empty__title">Conversations could not be loaded</p>
              <p class="empty__sub">{listError}</p>
              <button type="button" class="button" onClick={() => loadList()}>Try again</button>
            </div>
          )}
          {sorted.map((row, index) => {
            const selected = row.conversationId === activeId && view.kind === "messages";
            const unread = selected ? 0 : row.unreadCount;
            const group = row.conversationType === "group";
            const others = row.participants.filter((person) => person.id !== me.id);
            const draft = !selected && drafts.current.get(row.conversationId)?.trim();
            const who = row.lastMessageType === "system" || !row.lastMessage
              ? ""
              : row.lastSenderId === me.id ? "You: " : group && row.lastSenderUsername ? `${row.lastSenderUsername}: ` : "";
            return (
              <div key={row.conversationId}>
                {anyPinned && index === 0 && <p class="sidebar__label overline">Pinned</p>}
                {anyPinned && index === firstRest && <p class="sidebar__label sidebar__label--rest overline">Conversations</p>}
                <button
                  type="button"
                  class={`row${selected ? " is-selected" : ""}${unread ? " is-unread" : ""}`}
                  aria-current={selected ? "true" : undefined}
                  onClick={() => open(row.conversationId)}
                  onContextMenu={(event) => rowMenu(event, row)}
                >
                  {group ? (
                    <span class="row__pair">
                      <Avatar name={others[0]?.username ?? row.conversationName} src={others[0]?.avatar} size={25} />
                      <Avatar name={others[1]?.username ?? "?"} src={others[1]?.avatar} size={25} />
                    </span>
                  ) : (
                    <Avatar
                      name={row.primaryParticipant?.username ?? row.conversationName}
                      src={row.primaryParticipant?.avatar}
                      presence={row.presence ?? "offline"}
                    />
                  )}
                  <span class="row__text">
                    <span class="row__line">
                      <span class="row__name">{row.conversationName}</span>
                      {row.isPinned && <Icon name="push_pin" size={14} fill />}
                      {row.isMuted && <Icon name="notifications_off" size={14} />}
                      <span class="row__time">{shortTime(row.lastMessageAt)}</span>
                    </span>
                    <span class="row__line">
                      <span class="row__preview">
                        {draft ? <><b>Draft: </b>{draft}</> : `${who}${row.lastMessage ?? "No messages yet"}`}
                      </span>
                      {row.hasMention && unread > 0 && <span class="row__mention" title="You were mentioned">@</span>}
                      {unread > 0 && <span class={`count${row.isMuted ? " count--muted" : ""}`}>{unread}</span>}
                    </span>
                  </span>
                </button>
              </div>
            );
          })}
          {rows?.length === 0 && !listError && <EmptyState {...empty} />}
          {hasMore && (
            <div class="sidebar__more">
              <button type="button" class="button" onClick={() => loadList(query.current.pages + 1)}>Show more</button>
            </div>
          )}
        </div>

        <VoiceBar voice={voice} onOpen={openVoice} />
        <div class="sidebar__account" ref={accountRoot}>
          <button type="button" class={`account${accountMenu ? " is-open" : ""}`} aria-label="Account menu" aria-expanded={accountMenu} onClick={() => setAccountMenu(!accountMenu)}>
            <Avatar name={me.username} src={myAvatar} size={32} round presence="online" />
            <span class="account__text"><strong>{me.username}</strong><small>Online</small></span>
            <Icon name={accountMenu ? "expand_more" : "expand_less"} size={18} />
          </button>
          <IconButton icon="settings" label="Message settings" iconSize={18} onClick={() => setSettings(true)} />
          <IconButton
            icon={prefs.sound ? "volume_up" : "volume_off"}
            label={prefs.sound ? "Turn message sounds off" : "Turn message sounds on"}
            iconSize={18}
            onClick={() => onPrefs({ ...prefs, sound: !prefs.sound })}
          />
          {accountMenu && (
            <div class="popover account-menu">
              <button type="button" class="account-menu__profile" onClick={() => { setAccountMenu(false); openSite(profilePath(me.id)); }}>
                <Avatar name={me.username} src={myAvatar} size={40} round />
                <span><strong>{me.username}</strong><small>View profile</small></span>
              </button>
              <div class="menu">
                <button type="button" class="menu__item" onClick={() => { setAccountMenu(false); setSettings(true); }}>
                  <Icon name="settings" size={18} fill />Message settings
                </button>
                <span class="menu__rule" />
                <button type="button" class="menu__item" onClick={() => { setAccountMenu(false); onSignOut(); }}>
                  <Icon name="logout" size={18} fill />Sign out
                </button>
                {canQuit && (
                  <button type="button" class="menu__item" onClick={requestQuit}>
                    <Icon name="close" size={18} />Quit Invid Desktop
                  </button>
                )}
              </div>
            </div>
          )}
        </div>
      </aside>

      {voiceMode && <VoiceMain ui={voiceUi} />}
      {view.kind === "friends" && (
        <Friends
          session={session}
          friends={friends}
          requests={requests}
          onMessage={message}
          onChanged={() => { loadPeople(); onUnreadChanged(); }}
        />
      )}
      {view.kind === "compose" && (
        <Compose
          key={view.addTo?.conversationId ?? "new"}
          session={session}
          friends={friends}
          to={view.to}
          addTo={view.addTo}
          existing={(person) => rows?.some((row) => row.conversationType !== "group" && row.primaryParticipant?.id === person.id) ?? false}
          onClose={() => setView({ kind: "messages" })}
          onDone={started}
        />
      )}
      {view.kind === "messages" && (activeId ? (
        <ThreadView
          key={activeId}
          session={session}
          id={activeId}
          summary={active}
          unread={unreadAtOpen.current}
          draft={drafts.current.get(activeId) ?? ""}
          onDraft={(text) => drafts.current.set(activeId, text)}
          detailsOpen={detailsOpen}
          onToggleDetails={() => toggleDetails(!detailsOpen)}
          onChanged={changed}
          onGone={() => { setActiveId(null); changed(); }}
          onAddPeople={(thread) => setView({ kind: "compose", to: [], addTo: thread })}
        />
      ) : (
        <section class="thread thread--empty">
          <EmptyState icon="forum" title="Select a conversation" sub="Choose a conversation on the left, or start a new message." />
        </section>
      ))}

      {settings && (
        <Dialog
          title="Message settings"
          onClose={() => setSettings(false)}
          footer={<button type="button" class="button button--primary" onClick={() => setSettings(false)}>Done</button>}
        >
          <section class="settings">
            <h3><Icon name="notifications_off" size={18} />Notifications</h3>
            <Switch
              label="Mute all notifications"
              hint="Silences sounds, desktop notifications and taskbar flashes. Also in the tray menu."
              on={prefs.muted}
              onChange={(muted) => onPrefs({ ...prefs, muted })}
            />
          </section>
          <section class="settings">
            <h3><Icon name="volume_up" size={18} />Sounds</h3>
            <Switch
              label="Message sounds"
              hint="Play a sound when a message arrives"
              on={prefs.sound}
              onChange={(sound) => onPrefs({ ...prefs, sound })}
            />
            <Switch
              label="Play while Invid Desktop is in front"
              hint="Off means sounds only play when you are in another window"
              on={prefs.soundFocused}
              onChange={(soundFocused) => onPrefs({ ...prefs, soundFocused })}
            />
          </section>
          {openAtSignIn.available && (
            <section class="settings">
              <h3><Icon name="notifications" size={18} />Desktop</h3>
              <Switch
                label="Desktop notifications"
                hint="Show who wrote and what they said when Invid Desktop is not in front"
                on={prefs.desktop}
                onChange={(desktop) => onPrefs({ ...prefs, desktop })}
              />
              <Switch
                label="Flash the taskbar button"
                hint="Until you come back to the window"
                on={prefs.flash}
                onChange={(flash) => onPrefs({ ...prefs, flash })}
              />
              <Switch
                label="Open Invid Desktop when I sign in to my computer"
                hint="Starts in the tray so you don't miss messages"
                on={atSignIn}
                onChange={(on) => {
                  setAtSignIn(on);
                  openAtSignIn.set(on).catch((failure) => {
                    setAtSignIn(!on);
                    toastError("Couldn't change the start-up setting", failure);
                  });
                }}
              />
            </section>
          )}
        </Dialog>
      )}
      {confirm && <ConfirmDialog confirm={confirm} onClose={() => setConfirm(null)} />}
    </div>
  );
}

function Switch({ label, hint, on, onChange }: { label: string; hint: string; on: boolean; onChange: (on: boolean) => void }) {
  return (
    <label class="switch">
      <input type="checkbox" role="switch" checked={on} onChange={(event) => onChange(event.currentTarget.checked)} />
      <span class="switch__track" />
      <span class="switch__text"><span>{label}</span><small>{hint}</small></span>
    </label>
  );
}
