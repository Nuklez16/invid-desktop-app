import { useEffect, useRef } from "preact/hooks";
import { Icon, IconButton } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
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

/** Which panel beside the chat is open. */
export type SidePanel = "search" | "pins" | "threads" | null;

/**
 * A channel's name and topic, slow mode, threads, pins, search and the log,
 * and joining or leaving its voice. Files are in the channel's right-click menu.
 */
export function ChannelHeader({ voice, state, channel, showLog, newInLog, onLog, onJoin, panel, onPanel }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  showLog: boolean;
  /** Log entries since it was last open, for the badge. */
  newInLog: number;
  onLog: (open: boolean) => void;
  onJoin: () => void;
  panel: SidePanel;
  onPanel: (panel: SidePanel) => void;
}) {
  const voiced = channel.kind === "voice";
  const mine = state.channelId === channel.id;
  const offline = state.service !== "running";
  const slow = channel.slowmode ?? 0;
  const bypass = slow > 0 && voice.canIn(channel.id, "text.bypassSlowmode");
  return (
    <div class="voice__channel-head">
      {voiced ? (
        <div class="voice__channel-title">
          <strong><Icon name="volume_up" size={18} />{channel.name}<Sealing history={state.history} /></strong>
          {channel.topic && <small>{channel.topic}</small>}
        </div>
      ) : (
        <div class="voice__channel-title">
          <strong><Icon name="tag" size={18} />{channel.name}<Sealing history={state.history} /></strong>
          {channel.topic && <small>{channel.topic}</small>}
        </div>
      )}
      {slow > 0 && (
        <span
          class="vslowmode"
          role="img"
          aria-label={`Slow mode: ${slowmodeLabel(slow)}`}
          title={`Slow mode: ${slowmodeLabel(slow)}. Each person can send one message every ${slowmodeLabel(slow)}.${bypass ? " You aren't limited by it." : ""}`}
        >
          <Icon name="timer" size={16} />{slowmodeLabel(slow)}
        </span>
      )}
      <IconButton icon="forum" label={panel === "threads" ? "Hide threads" : "Threads"} size="md" active={panel === "threads"} onClick={() => onPanel(panel === "threads" ? null : "threads")} />
      <IconButton icon="push_pin" label={panel === "pins" ? "Hide pinned messages" : "Pinned messages"} size="md" active={panel === "pins"} onClick={() => onPanel(panel === "pins" ? null : "pins")} />
      <SearchBox voice={voice} onOpen={() => onPanel("search")} />
      <span class="vbadged">
        <IconButton
          icon="history"
          label={showLog ? "Hide the server log" : newInLog ? `Show the server log, ${newInLog} new` : "Show the server log"}
          size="md"
          active={showLog}
          onClick={() => onLog(!showLog)}
        />
        {!showLog && newInLog > 0 && <span class="vbadge" aria-hidden="true">{newInLog > 99 ? "99+" : newInLog}</span>}
      </span>
      {!voiced ? null : mine ? (
        <>
          <VoiceStatus state={state} />
          <button type="button" class="button button--sm" onClick={() => act("Couldn't leave the channel", voice.leave())}>Leave</button>
        </>
      ) : (
        <button type="button" class="button button--primary button--sm" disabled={offline} title={offline ? "Voice is offline on this server" : undefined} onClick={onJoin}>
          <Icon name="volume_up" size={16} />Join voice
        </button>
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

/** Shown beside Leave only while voice isn't simply working; the voice bar's dot says it is. */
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

/** The lock beside a channel's name, and the history notice when the operator can read text history. */
function Sealing({ history }: { history: boolean }) {
  return (
    <>
      <span class="vseal" role="img" aria-label="End-to-end encrypted" title="End-to-end encrypted"><Icon name="lock" size={15} /></span>
      {history && (
        <span class="vseal vseal--history" role="img" aria-label="History on this server can be read by its operator" title="History on this server can be read by its operator. Its operator lets newcomers read text history straight away, so the server holds a key to it.">
          <Icon name="visibility" size={15} />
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
