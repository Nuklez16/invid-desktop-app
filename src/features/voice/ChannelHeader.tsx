import { useEffect, useRef, useState } from "preact/hooks";
import { Icon, IconButton, useDismiss } from "../../components/ui";
import { hasFeature, type VoiceClient, type VoiceState } from "../../services/voice/client";
import type { ScreenShare } from "../../services/voice/media";
import type { Channel } from "../../services/voice/types";
import { SearchBox } from "./SearchPanel";
import { act } from "./util";

/** Slow mode choices for a channel's settings, in seconds (the server takes 0 to 21600). */
export const SLOWMODE_CHOICES: { seconds: number; label: string }[] = [
  { seconds: 0, label: "Off" },
  { seconds: 5, label: "5s" },
  { seconds: 10, label: "10s" },
  { seconds: 15, label: "15s" },
  { seconds: 30, label: "30s" },
  { seconds: 60, label: "1m" },
  { seconds: 120, label: "2m" },
  { seconds: 300, label: "5m" },
  { seconds: 600, label: "10m" },
  { seconds: 900, label: "15m" },
  { seconds: 1800, label: "30m" },
  { seconds: 3600, label: "1h" },
  { seconds: 7200, label: "2h" },
  { seconds: 21600, label: "6h" },
];

/** "30s", "2m", "1h", "1m 30s": slow mode as the header shows it. */
export function slowmodeLabel(seconds: number): string {
  const choice = SLOWMODE_CHOICES.find((item) => item.seconds === seconds);
  if (choice) return choice.label;
  const parts = [[Math.floor(seconds / 3600), "h"], [Math.floor((seconds % 3600) / 60), "m"], [seconds % 60, "s"]] as const;
  return parts.filter(([value]) => value > 0).map(([value, unit]) => `${value}${unit}`).join(" ") || "Off";
}

/** Which panel beside the chat is open; one at a time. */
export type SidePanel = "search" | "pins" | "threads" | "log" | "users" | "info" | null;

/**
 * A channel's name, lock, slow mode and topic; search, Channel info, a menu
 * for threads, pins, the User List, the server log and leaving the server;
 * and joining or leaving its voice.
 * Files are in the channel's right-click menu.
 */
export function ChannelHeader({ voice, state, channel, newInLog, onJoin, panel, onPanel, onLeaveServer }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  /** Log entries since it was last open, for the badge. */
  newInLog: number;
  onJoin: () => void;
  panel: SidePanel;
  onPanel: (panel: SidePanel) => void;
  /** Asks to leave the server for good (shown when the server supports member.leave). */
  onLeaveServer: () => void;
}) {
  const [menu, setMenu] = useState(false);
  const menuRoot = useRef<HTMLDivElement>(null);
  useDismiss(menu, () => setMenu(false), menuRoot);
  const voiced = channel.kind === "voice";
  const mine = state.channelId === channel.id;
  const offline = state.service !== "running";
  const locked = !voice.canIn(channel.id, "voice.connect");
  const slow = channel.slowmode ?? 0;
  const bypass = slow > 0 && voice.canIn(channel.id, "text.bypassSlowmode");
  const newCount = newInLog > 99 ? "99+" : String(newInLog);
  const pick = (next: SidePanel) => {
    setMenu(false);
    onPanel(next);
  };
  return (
    <div class="voice__channel-head">
      <div class="voice__channel-title">
        <strong><Icon name={voiced ? "volume_up" : "tag"} size={18} /><span>{channel.name}</span></strong>
        <small>
          <Sealing history={state.history} />
          {slow > 0 && (
            <span
              class="vslowmode"
              role="img"
              aria-label={`Slow mode: ${slowmodeLabel(slow)}`}
              title={`Slow mode: ${slowmodeLabel(slow)}. Each person can send one message every ${slowmodeLabel(slow)}.${bypass ? " You aren't limited by it." : ""}`}
            >
              <Icon name="timer" size={13} />{slowmodeLabel(slow)}
            </span>
          )}
          {channel.topic && <><span aria-hidden="true">·</span><span class="voice__channel-topic">{channel.topic}</span></>}
        </small>
      </div>
      <div class="voice__channel-tools">
        <SearchBox voice={voice} onOpen={() => onPanel("search")} />
        <button
          type="button"
          class={`icon-button${panel === "info" ? " is-active" : ""}`}
          aria-pressed={panel === "info"}
          aria-label="Channel info"
          title="Channel info"
          onClick={() => pick(panel === "info" ? null : "info")}
        >
          <Icon name="info" />
        </button>
        <div class="popover-anchor vbadged" ref={menuRoot}>
          <button
            type="button"
            class="icon-button icon-button--outlined"
            aria-haspopup="menu"
            aria-expanded={menu}
            aria-label={newInLog ? `More channel actions, ${newInLog} new in the server log` : "More channel actions"}
            title="More channel actions"
            onClick={() => setMenu(!menu)}
          >
            <Icon name="more_horiz" />
          </button>
          {newInLog > 0 && <span class="vbadge" aria-hidden="true">{newCount}</span>}
          {menu && (
            <div class="popover menu voice__channel-menu" role="menu" aria-label="Channel actions">
              <button type="button" role="menuitem" class="menu__item" onClick={() => pick("threads")}><Icon name="forum" size={18} />Threads</button>
              <button type="button" role="menuitem" class="menu__item" onClick={() => pick("pins")}><Icon name="push_pin" size={18} />Pinned messages</button>
              {hasFeature(state, "members.list") && (
                <button type="button" role="menuitemcheckbox" aria-checked={panel === "users"} class="menu__item" onClick={() => pick(panel === "users" ? null : "users")}>
                  <Icon name="group" size={18} /><span class="voice__channel-menu-label">User List</span>
                  {panel === "users" && <Icon name="check" size={16} class="voice__channel-menu-check" />}
                </button>
              )}
              <button type="button" role="menuitem" class="menu__item" aria-label={newInLog ? `Server log, ${newInLog} new` : undefined} onClick={() => pick("log")}>
                <Icon name="history" size={18} /><span class="voice__channel-menu-label">Server log</span>
                {newInLog > 0 && <span class="count">{newCount}</span>}
              </button>
              {hasFeature(state, "member.leave") && (
                <>
                  <span class="menu__rule" role="separator" />
                  <button type="button" role="menuitem" class="menu__item is-danger" onClick={() => { setMenu(false); onLeaveServer(); }}>
                    <Icon name="logout" size={18} />Leave server
                  </button>
                </>
              )}
            </div>
          )}
        </div>
      </div>
      {voiced && (mine || !locked) && (
        <div class="voice__channel-voice">
          {mine ? (
            <>
              <VoiceStatus state={state} />
              <button type="button" class="button button--sm" onClick={() => act("Couldn't leave the channel", voice.leave())}>
                <Icon name="call_end" size={16} class="voice__leave-icon" />Leave voice
              </button>
            </>
          ) : (
            <button type="button" class="button button--primary button--sm" disabled={offline} title={offline ? "Voice is offline on this server" : undefined} onClick={onJoin}>
              <Icon name="volume_up" size={16} />Join voice
            </button>
          )}
        </div>
      )}
    </div>
  );
}

/** How this person's voice is: "Voice connected", "Securing voice…", "Voice failed"... */
export function voiceStatusLabel(state: Pick<VoiceState, "media" | "voiceSecured">): string {
  // Connected but without its key yet, nothing is sent: the voice is being secured.
  if (state.media === "on" && !state.voiceSecured) return "Securing voice…";
  return { off: "Not connected", connecting: "Connecting voice", on: "Voice connected", reconnecting: "Reconnecting voice", failed: "Voice failed" }[state.media];
}

/** Shown beside Leave voice only while voice isn't simply working; the voice bar's dot says it is. */
function VoiceStatus({ state }: { state: VoiceState }) {
  const securing = state.media === "on" && !state.voiceSecured;
  if (state.media === "on" && !securing) return null;
  const label = voiceStatusLabel(state);
  return (
    <span class={`voice-status voice-status--${securing ? "connecting" : state.media}`} role="status" title={state.mediaError || undefined}>
      {label}
    </span>
  );
}

/** The lock under a channel's name, and the history notice when the operator can read text history. */
function Sealing({ history }: { history: boolean }) {
  return (
    <>
      <span class="vseal" role="img" aria-label="End-to-end encrypted" title="End-to-end encrypted"><Icon name="lock" size={13} /></span>
      {history && (
        <span class="vseal vseal--history" role="img" aria-label="History on this server can be read by its operator" title="History on this server can be read by its operator. Its operator lets newcomers read text history straight away, so the server holds a key to it.">
          <Icon name="visibility" size={13} />
        </span>
      )}
    </>
  );
}

/** The screen shares in the channel you are in, above its chat. */
export function Stage({ voice, shares }: { voice: VoiceClient; shares: ScreenShare[] }) {
  if (shares.length === 0) return null;
  return (
    <div class="stage" aria-label="Screen shares">
      {shares.map((share) => <ShareTile key={share.userId} share={share} onMute={(muted) => voice.setStreamMuted(share.userId, muted)} />)}
    </div>
  );
}

function ShareTile({ share, onMute }: { share: ScreenShare; onMute: (muted: boolean) => void }) {
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => (video.current ? share.attach(video.current) : undefined), [share.attach]);
  return (
    <figure class="stage__tile">
      <video ref={video} autoplay playsInline muted />
      <figcaption>
        <Icon name="cast" size={16} />{share.username}'s screen
        <button
          type="button"
          class={`icon-button${share.muted ? " is-off" : ""}`}
          aria-pressed={share.muted}
          aria-label={share.muted ? `Unmute ${share.username}'s stream` : `Mute ${share.username}'s stream`}
          title={share.muted ? "Unmute this stream's sound" : "Mute this stream's sound, for you only"}
          onClick={() => onMute(!share.muted)}
        >
          <Icon name={share.muted ? "volume_off" : "volume_up"} />
        </button>
        <IconButton icon="fullscreen" label={`Watch ${share.username}'s screen full screen`} onClick={() => void video.current?.requestFullscreen().catch(() => undefined)} />
      </figcaption>
    </figure>
  );
}
