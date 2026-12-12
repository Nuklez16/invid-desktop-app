import { useEffect, useRef } from "preact/hooks";
import { Icon, IconButton } from "../../components/ui";
import type { VoiceClient, VoiceState } from "../../services/voice/client";
import type { ScreenShare } from "../../services/voice/media";
import type { Channel } from "../../services/voice/types";
import { act } from "./util";

/** A channel's name and topic, the log and files buttons, and joining or leaving its voice. */
export function ChannelHeader({ voice, state, channel, showLog, newInLog, onLog, onFiles, onJoin }: {
  voice: VoiceClient;
  state: VoiceState;
  channel: Channel;
  showLog: boolean;
  /** Log entries since it was last open, for the badge. */
  newInLog: number;
  onLog: (open: boolean) => void;
  onFiles: () => void;
  onJoin: () => void;
}) {
  const voiced = channel.kind === "voice";
  const mine = state.channelId === channel.id;
  const offline = state.service !== "running";
  return (
    <div class="voice__channel-head">
      {voiced ? (
        <div class="voice__channel-title">
          <strong><Icon name="volume_up" size={18} />{channel.name}<Sealing history={state.history} /></strong>
          <small>{channel.topic && `${channel.topic} · `}{channel.bitrate / 1000} kbps Opus{channel.screenshare && " · screen sharing up to 1080p"}</small>
        </div>
      ) : (
        <div class="voice__channel-title">
          <strong><Icon name="tag" size={18} />{channel.name}<Sealing history={state.history} /></strong>
          {channel.topic && <small>{channel.topic}</small>}
        </div>
      )}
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
      <IconButton icon="folder" label={`Files in ${channel.name}`} size="md" onClick={onFiles} />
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

function VoiceStatus({ state }: { state: VoiceState }) {
  // Connected but without its key yet, nothing is sent: the voice is being secured.
  const securing = state.media === "on" && !state.voiceSecured;
  const label = securing ? "Securing voice…" : { off: "Not connected", connecting: "Connecting voice", on: "Voice connected", reconnecting: "Reconnecting voice", failed: "Voice failed" }[state.media];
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
