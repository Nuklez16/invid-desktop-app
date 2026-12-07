import { button, errorMessage, loading, state } from "../../components/ui";
import type { Session } from "../../services/api/auth";
import { listConversations, openConversation, type Conversation, type Filter, type Message } from "../../services/api/messages";

const filters: [Filter, string][] = [
  ["all", "All"], ["unread", "Unread"], ["groups", "Groups"], ["archived", "Archived"],
];

const dateFormat = new Intl.DateTimeFormat("en-AU", { month: "short", day: "numeric" });
const timeFormat = new Intl.DateTimeFormat("en-AU", { dateStyle: "medium", timeStyle: "short" });

function time(value: string | null, format: Intl.DateTimeFormat): HTMLTimeElement {
  const element = document.createElement("time");
  const date = new Date(value ?? "");
  if (!Number.isNaN(date.getTime())) {
    element.dateTime = date.toISOString();
    element.textContent = format.format(date);
  }
  return element;
}

export function inbox(session: Session, signal: AbortSignal): HTMLElement {
  const screen = document.createElement("section");
  screen.className = "workspace inbox";
  screen.innerHTML = `
    <header class="page-heading">
      <h1 tabindex="-1">Messages</h1>
      <button type="button" class="button button--secondary">Refresh</button>
    </header>
    <div class="inbox-grid panel">
      <aside class="inbox-list" aria-label="Conversations">
        <div class="inbox-controls">
          <form class="search-form" role="search">
            <input type="search" aria-label="Search conversations" placeholder="Search conversations" maxlength="80">
            <button type="submit" class="button button--secondary">Search</button>
          </form>
          <div class="filters" role="group" aria-label="Filter conversations"></div>
        </div>
        <div class="conversation-list"></div>
      </aside>
      <section class="thread" aria-label="Selected conversation">
        <div class="thread-header" hidden>
          <button type="button" class="button button--ghost thread-back">Back to messages</button>
          <h2 tabindex="-1"></h2>
        </div>
        <div class="thread-body"></div>
      </section>
    </div>
  `;

  const list = screen.querySelector<HTMLElement>(".conversation-list")!;
  const tabs = screen.querySelector(".filters")!;
  const search = screen.querySelector<HTMLInputElement>("input")!;
  const form = screen.querySelector("form")!;
  const threadHeader = screen.querySelector<HTMLElement>(".thread-header")!;
  const threadTitle = screen.querySelector<HTMLElement>(".thread-header h2")!;
  const threadBody = screen.querySelector<HTMLElement>(".thread-body")!;
  const refresh = screen.querySelector<HTMLButtonElement>(".page-heading button")!;

  let filter: Filter = "all";
  let query = "";
  let page = 1;
  let active: Conversation | undefined;
  let listRequest: AbortController | undefined;
  let threadRequest: AbortController | undefined;
  let rows = new Map<string, { element: HTMLButtonElement; unread: HTMLElement }>();
  const read = new Set<string>();
  const controls = new Map<Filter, HTMLButtonElement>();

  function syncSelection() {
    for (const [id, row] of rows) {
      if (id === active?.conversationId) row.element.setAttribute("aria-current", "true");
      else row.element.removeAttribute("aria-current");
      if (read.has(id)) row.unread.hidden = true;
    }
  }

  function renderRow(item: Conversation) {
    const row = button("", "conversation");
    const avatar = document.createElement("span");
    avatar.className = "avatar";
    avatar.setAttribute("aria-hidden", "true");
    avatar.textContent = Array.from(item.conversationName.trim())[0]?.toUpperCase() || "?";
    const text = document.createElement("span");
    text.className = "conversation-text";
    const name = document.createElement("strong");
    name.textContent = item.conversationName;
    const preview = document.createElement("span");
    preview.className = "preview";
    preview.textContent = item.lastMessage || "No messages yet";
    text.append(name, preview);
    const meta = document.createElement("span");
    meta.className = "conversation-meta";
    const unread = document.createElement("span");
    unread.className = "unread";
    const count = Number(item.unreadCount) || 0;
    unread.hidden = count <= 0;
    unread.textContent = String(count);
    unread.setAttribute("aria-label", `${count} unread`);
    meta.append(time(item.lastMessageAt, dateFormat), unread);
    row.append(avatar, text, meta);
    row.onclick = () => void select(item, true);
    rows.set(item.conversationId, { element: row, unread });
    return row;
  }

  async function loadList(targetPage = 1) {
    listRequest?.abort();
    const current = new AbortController();
    listRequest = current;
    const requestSignal = AbortSignal.any([signal, current.signal]);
    const firstPage = targetPage === 1;
    if (firstPage) {
      rows = new Map();
      list.replaceChildren();
    }
    list.querySelector(".list-footer")?.remove();
    const footer = document.createElement("div");
    footer.className = "list-footer";
    footer.append(loading("Loading conversations…"));
    list.append(footer);

    try {
      const result = await listConversations(session, filter, query, targetPage, requestSignal);
      if (requestSignal.aborted) return;
      page = targetPage;
      const newRows = result.conversations
        .filter((item) => !rows.has(item.conversationId))
        .map(renderRow);
      footer.before(...newRows);
      syncSelection();
      footer.replaceChildren();
      if (result.hasMore) {
        const more = button("Load more");
        more.onclick = () => void loadList(page + 1);
        footer.append(more);
      } else if (!rows.size) {
        footer.append(state(
          query ? "No results" : "No conversations",
          query ? "Try a different search." : "There are no conversations in this view.",
        ));
      }
    } catch (failure) {
      if (requestSignal.aborted) return;
      const retry = button("Try again");
      retry.onclick = () => void loadList(targetPage);
      footer.replaceChildren(state("Messages unavailable", errorMessage(failure), retry));
    }
  }

  function startList() {
    for (const [key, control] of controls) {
      control.setAttribute("aria-pressed", String(key === filter));
    }
    void loadList();
  }

  for (const [key, label] of filters) {
    const control = button(label, "filter");
    control.onclick = () => {
      filter = key;
      startList();
    };
    tabs.append(control);
    controls.set(key, control);
  }

  form.onsubmit = (event) => {
    event.preventDefault();
    query = search.value.trim();
    startList();
  };
  search.addEventListener("search", () => {
    if (!search.value && query) form.requestSubmit();
  });

  function clearThread(restoreFocus = false) {
    const previous = active;
    active = undefined;
    threadRequest?.abort();
    threadHeader.hidden = true;
    screen.classList.remove("inbox--thread-open");
    threadBody.replaceChildren(state("Select a conversation", "Choose a conversation to read your messages."));
    syncSelection();
    if (restoreFocus && previous) rows.get(previous.conversationId)?.element.focus();
  }

  async function select(item: Conversation, focusHeading = false) {
    active = item;
    syncSelection();
    screen.classList.add("inbox--thread-open");
    threadHeader.hidden = false;
    threadTitle.textContent = item.conversationName;
    if (focusHeading) threadTitle.focus();
    threadBody.replaceChildren(loading("Loading conversation…"));

    threadRequest?.abort();
    const current = new AbortController();
    threadRequest = current;
    const requestSignal = AbortSignal.any([signal, current.signal]);

    try {
      const result = await openConversation(session, item.conversationId, requestSignal);
      if (requestSignal.aborted) return;
      read.add(item.conversationId);
      syncSelection();
      threadTitle.textContent = result.conversationName;
      if (!result.messages.length) {
        threadBody.replaceChildren(state("No messages yet", "Messages will appear here when they are sent."));
        return;
      }
      const history = document.createElement("ol");
      history.className = "message-history";
      history.append(...result.messages.map((message) => messageRow(message, session.user.id)));
      const older = document.createElement("div");
      older.className = "older-messages";
      threadBody.replaceChildren(older, history);
      threadBody.scrollTop = threadBody.scrollHeight;
      setEarlier(result.messages[0].id, result.hasMore);

      function setEarlier(before: Message["id"], hasMore: boolean) {
        older.replaceChildren();
        if (!hasMore) return;
        const more = button("Load earlier messages");
        more.onclick = async () => {
          more.disabled = true;
          older.replaceChildren(loading("Loading earlier messages…"));
          try {
            const result = await openConversation(session, item.conversationId, requestSignal, before);
            if (requestSignal.aborted) return;
            const previous = history.firstElementChild;
            const previousTop = previous?.getBoundingClientRect().top ?? 0;
            history.prepend(...result.messages.map((message) => messageRow(message, session.user.id)));
            setEarlier(result.messages[0]?.id ?? before, result.hasMore && result.messages.length > 0);
            if (previous) threadBody.scrollTop += previous.getBoundingClientRect().top - previousTop;
          } catch (failure) {
            if (requestSignal.aborted) return;
            setEarlier(before, true);
            const error = document.createElement("p");
            error.className = "form-message";
            error.setAttribute("role", "alert");
            error.textContent = errorMessage(failure);
            older.prepend(error);
          }
        };
        older.append(more);
      }
    } catch (failure) {
      if (requestSignal.aborted) return;
      const retry = button("Try again");
      retry.onclick = () => void select(item);
      threadBody.replaceChildren(state("Conversation unavailable", errorMessage(failure), retry));
    }
  }

  screen.querySelector<HTMLButtonElement>(".thread-back")!.onclick = () => clearThread(true);
  refresh.onclick = () => {
    read.clear();
    void loadList();
    if (active) void select(active);
  };

  clearThread();
  startList();
  return screen;
}

function messageRow(message: Message, userId: string | number): HTMLLIElement {
  const row = document.createElement("li");
  const own = message.senderId !== null && String(message.senderId) === String(userId);
  row.className = message.type === "system" ? "message message--system" : own ? "message message--own" : "message";
  if (message.type !== "system") {
    const meta = document.createElement("div");
    meta.className = "message-meta";
    const sender = document.createElement("strong");
    sender.textContent = own ? "You" : message.senderUsername || "Deleted User";
    meta.append(sender, time(message.createdAt, timeFormat));
    row.append(meta);
  }
  const text = document.createElement("p");
  text.className = "message-body";
  const hasAttachment = Boolean(message.media?.length || message.pendingAttachments?.length);
  text.textContent = message.message || (hasAttachment ? "Attachment" : "");
  row.append(text);
  if (message.message && hasAttachment) {
    const note = document.createElement("p");
    note.className = "attachment-note";
    note.textContent = "Attachment";
    row.append(note);
  }
  return row;
}
