import { useEffect, useRef, useState } from "preact/hooks";
import { nameColour } from "../../services/voice/permissions";
import type { Confirm } from "../../components/confirm";
import { toastError } from "../../components/toast";
import { Icon, OffIcon } from "../../components/ui";
import { loadVoicePrefs, onVoicePrefs, saveVoicePrefs } from "../../services/voice/bookmarks";
import { hasFeature, type VoiceClient, type VoiceState } from "../../services/voice/client";
import { logRead, newInLog as countNewInLog } from "../../services/voice/logCount";
import type { Channel, Member, TextMessage, Thread, ThreadRef } from "../../services/voice/types";
import { qualityText, ServerLogPanel, signalLevel } from "./Chat";
import { ChannelComposer, useAttachments } from "./ChannelComposer";
import { ChannelHeader, Stage, type SidePanel } from "./ChannelHeader";
import { ChannelInfo } from "./ChannelInfo";
import { ChannelMessages } from "./ChannelMessages";
import { PinsPanel } from "./PinsPanel";
import { SEARCH_BOX_ID, SearchPanel } from "./SearchPanel";
import { CreateThreadDialog, ThreadLoading, ThreadPanel, ThreadsPanel } from "./ThreadPanel";
import { useConversation } from "./useConversation";
import { MembersPanel } from "./MembersPanel";
import { act } from "./util";

/** The search results stay open from one channel to the next, as Discord keeps them. */
const keptPanel = new WeakMap<VoiceClient, SidePanel>();
/** The last server log entry seen, per server: the log is the whole server's, so switching channels keeps it. */
const keptSeenSeq = new WeakMap<VoiceClient, number>();

/**
 * One channel on screen: its header, screen shares, chat and message box, an
 * open thread beside them, and one of search, pins, threads, the server log,
 * the Members panel or Channel info beside that. Replies, edits in place, reactions and deletes
 * are handled by useConversation.
 */
export function ChannelPane({ voice, state, channel, draft, onDraft, onJoin, onConfirm, onMemberMenu, onLeaveServer }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  draft: string;
  onDraft: (text: string) => void;
  onJoin: () => void;
  onConfirm: (confirm: Confirm) => void;
  /** A person's right-click menu; `offline` for someone known but not connected. */
  onMemberMenu: (event: MouseEvent, member: Member, offline?: boolean) => void;
  /** Asks to leave the server for good. */
  onLeaveServer: () => void;
}) {
  const mine = state.channelId === channel.id;
  /** The last log entry seen with the log open (or muted), for the badge on its button. */
  const [seenSeq, setSeenSeqState] = useState(() => keptSeenSeq.get(voice) ?? 0);
  const [logMuted, setLogMuted] = useState(() => loadVoicePrefs().logMuted);
  useEffect(() => onVoicePrefs((prefs) => setLogMuted(prefs.logMuted)), []);
  const [panel, setPanelState] = useState<SidePanel>(() => {
    const prefs = loadVoicePrefs();
    return keptPanel.get(voice) === "search" ? "search" : prefs.showLog ? "log" : prefs.showUsers ? "users" : null;
  });
  /** The thread open beside the chat. */
  const [threadId, setThreadId] = useState<string | null>(null);
  /** "Create thread": from a message, or (null) in the channel. */
  const [creating, setCreating] = useState<{ message: TextMessage | null } | null>(null);
  const attachments = useAttachments(voice, channel.id);
  const handledJump = useRef(state.jump?.seq ?? 0);

  const setPanel = (next: SidePanel) => {
    setPanelState(next);
    keptPanel.set(voice, next);
    // The log or the Members panel, left open, opens again with the next channel and next time.
    if ((next === "log") !== (panel === "log") || (next === "users") !== (panel === "users")) {
      saveVoicePrefs({ ...loadVoicePrefs(), showLog: next === "log", showUsers: next === "users" });
    }
  };

  function openThread(ref: Pick<ThreadRef, "id"> | Thread) {
    setThreadId(ref.id);
    if (state.threads[ref.id]) return;
    voice.findThread(ref.id, channel.id).then((found) => {
      if (!found) {
        setThreadId((current) => (current === ref.id ? null : current));
        toastError("Couldn't open the thread", new Error("That thread was deleted."));
      }
    }, (failure) => toastError("Couldn't open the thread", failure));
  }

  const conversation = useConversation({
    voice,
    state,
    place: { channelId: channel.id, parentId: channel.id, thread: false },
    onConfirm,
    onCreateThread: (message) => setCreating({ message }),
    onOpenThread: openThread,
  });

  useEffect(() => {
    voice.view(channel.id);
    voice.loadText(channel.id).catch((failure) => toastError("Couldn't load the chat", failure));
    const onFocus = () => voice.view(channel.id);
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
      voice.view(null);
    };
  }, []);

  // Ctrl+F searches, while this channel is on screen.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== "f") return;
      const box = document.getElementById(SEARCH_BOX_ID) as HTMLInputElement | null;
      if (!box || !box.offsetParent) return;
      event.preventDefault();
      box.focus();
      box.select();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // A jump to a message in one of this channel's threads opens it beside the chat.
  useEffect(() => {
    const jump = state.jump;
    if (!jump || jump.seq === handledJump.current) return;
    handledJump.current = jump.seq;
    const thread = state.threads[jump.channelId];
    if (thread?.parentId === channel.id) setThreadId(thread.id);
  }, [state.jump, state.threads]);

  const thread = threadId ? state.threads[threadId] : undefined;
  // A thread deleted while open closes.
  const shownThread = useRef<string | null>(null);
  useEffect(() => {
    if (thread) shownThread.current = thread.id;
    else if (threadId && shownThread.current === threadId) setThreadId(null);
  }, [threadId, thread]);

  const myQuality = state.me ? state.quality[state.me.id] : undefined;
  const shaky = mine && state.media === "on" && signalLevel(myQuality) === 1;
  const lastSeq = state.log.at(-1)?.seq ?? 0;
  // While the log is open, or its feed muted, everything in it counts as seen.
  const logShown = panel === "log";
  const logView = { open: logShown, muted: logMuted };
  useEffect(() => {
    if (!logRead(logView) || seenSeq >= lastSeq) return;
    keptSeenSeq.set(voice, lastSeq);
    setSeenSeqState(lastSeq);
  }, [logShown, logMuted, lastSeq]);
  const newInLog = countNewInLog(state.log, seenSeq, logView);

  /** Shows a message from search or pins: here, in a thread of this channel, or (via state.jump) elsewhere. */
  function jumpTo(channelId: string, messageId: number) {
    act("Couldn't show that message", voice.jumpTo(channelId, messageId));
  }

  const label = channel.kind === "voice" ? channel.name : `#${channel.name}`;

  return (
    <div class="voice__main">
      <ChannelHeader
        voice={voice}
        state={state}
        channel={channel}
        newInLog={newInLog}
        onJoin={onJoin}
        panel={panel}
        onPanel={setPanel}
        onLeaveServer={onLeaveServer}
      />

      {state.service !== "running" && (
        <div class="vvoice-off" role="status">
          <OffIcon name="mic" size={18} />
          <span><strong>Voice is offline on this server.</strong> Text channels still work. You can join voice again once the server's voice service is back.</span>
        </div>
      )}

      {shaky && myQuality && (
        <div class="alert alert--danger vshaky" role="alert">
          <Icon name="warning" size={18} />Your connection is unstable. {qualityText(myQuality)}.
        </div>
      )}

      <div class="voice__body">
        <div class="voice__column">
          <Stage voice={voice} shares={mine ? state.shares : []} />
          <ChannelMessages
            voice={voice}
            state={state}
            channelId={channel.id}
            name={channel.name}
            editing={conversation.editing}
            reactingId={conversation.reactingId}
            actions={conversation.actions}
            onDropFiles={attachments.attach}
          />
          <ChannelComposer
            voice={voice}
            state={state}
            place={{ channelId: channel.id, parentId: channel.id, label }}
            field={conversation.field}
            draft={draft}
            onDraft={onDraft}
            attachments={attachments}
            replying={conversation.replying}
            onCancelReply={() => conversation.setReplying(null)}
            onSent={() => conversation.setReplying(null)}
            onEditLast={conversation.editLast}
          />
        </div>
        {threadId && (thread
          ? <ThreadPanel key={thread.id} voice={voice} state={state} channel={channel} thread={thread} onConfirm={onConfirm} onClose={() => setThreadId(null)} />
          : <ThreadLoading onClose={() => setThreadId(null)} />)}
        {panel === "search" && (
          <SearchPanel voice={voice} colourOf={(id) => nameColour(state, id)} onJump={(result) => jumpTo(result.channelId, result.id)} onClose={() => setPanel(null)} />
        )}
        {panel === "pins" && (
          <PinsPanel voice={voice} state={state} channelId={channel.id} name={label} onJump={(message) => jumpTo(message.channelId, message.id)} onClose={() => setPanel(null)} />
        )}
        {panel === "threads" && (
          <ThreadsPanel voice={voice} state={state} channel={channel} onOpen={openThread} onCreate={() => setCreating({ message: null })} onClose={() => setPanel(null)} />
        )}
        {logShown && <ServerLogPanel state={state} voice={voice} onClose={() => setPanel(null)} />}
        {panel === "users" && hasFeature(state, "members.list") && (
          <MembersPanel state={state} onMemberMenu={onMemberMenu} onLoad={() => voice.listMembers()} onClose={() => setPanel(null)} />
        )}
        {panel === "info" && <ChannelInfo voice={voice} state={state} channel={channel} label={label} onClose={() => setPanel(null)} />}
      </div>
      {conversation.overlays}
      {creating && (
        <CreateThreadDialog voice={voice} channel={channel} message={creating.message} onCreated={openThread} onClose={() => setCreating(null)} />
      )}
    </div>
  );
}
