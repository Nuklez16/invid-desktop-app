import { voiceStatusLabel } from "./ChannelHeader";
import { toastError } from "../../components/toast";
import { Icon, OffIcon } from "../../components/ui";
import { serverLabel, useVoice, type VoiceClient } from "../../services/voice/client";

/**
 * The voice controls above the account bar, there for as long as a server is
 * connected so mute and disconnect are one click away from any screen.
 */
export function VoiceBar({ voice, onOpen }: { voice: VoiceClient; onOpen: () => void }) {
  const state = useVoice(voice);
  if (state.phase === "idle") return null;

  const channel = state.channels.find((item) => item.id === state.channelId);
  const inVoice = Boolean(channel);
  const waiting = state.phase !== "connected" || state.media === "connecting" || state.media === "reconnecting";
  // Voice went to another of this person's devices (voice.elsewhere).
  const elsewhere = !channel && state.phase === "connected" ? state.channels.find((item) => item.id === state.voiceElsewhere) : undefined;
  const where = state.phase === "reconnecting" ? "Reconnecting…"
    : state.phase === "connecting" ? "Connecting…"
      : channel ? channel.name : elsewhere ? "Voice is on your other device" : "Not in a channel";
  const serverMuted = Boolean(state.me?.serverMuted);

  return (
    <div class="voicebar" role="group" aria-label="Voice">
      <button type="button" class="voicebar__where" title="Open server" onClick={onOpen}>
        <span class={`voicebar__dot${waiting ? " is-waiting" : inVoice && state.media === "on" ? " is-on" : ""}`} title={inVoice ? voiceStatusLabel(state) : undefined} />
        {/* The channel header no longer says "Voice connected"; screen readers hear it here. */}
        <span class="visually-hidden" role="status">{inVoice ? voiceStatusLabel(state) : ""}</span>
        <span class="voicebar__text"><strong>{where}</strong><small>{elsewhere ? `${elsewhere.name} · ${serverLabel(state)}` : serverLabel(state)}</small></span>
      </button>
      {elsewhere && (
        <button
          type="button"
          class="button button--sm voicebar__take"
          title={`Join ${elsewhere.name} here, taking voice from your other device`}
          onClick={() => voice.join(elsewhere.id).catch((failure) => toastError("Couldn't take voice back", failure))}
        >Take voice back</button>
      )}
      <button
        type="button"
        class={`icon-button icon-button--md${state.muted || serverMuted ? " is-off" : ""}`}
        aria-label={serverMuted ? "Muted by an admin" : state.muted ? "Unmute microphone" : "Mute microphone"}
        aria-pressed={state.muted || serverMuted}
        title={serverMuted ? "Muted by an admin" : state.muted ? "Unmute microphone" : "Mute microphone"}
        disabled={serverMuted}
        onClick={() => voice.setMuted(!state.muted)}
      >
        {state.muted || serverMuted ? <OffIcon name="mic" size={20} /> : <Icon name="mic" size={20} />}
      </button>
      <button
        type="button"
        class={`icon-button icon-button--md${state.deafened ? " is-off" : ""}`}
        aria-label={state.deafened ? "Undeafen" : "Deafen"}
        aria-pressed={state.deafened}
        title={state.deafened ? "Undeafen: hear the channel again" : "Deafen: stop hearing the channel"}
        onClick={() => voice.setDeafened(!state.deafened)}
      >
        <Icon name={state.deafened ? "volume_off" : "volume_up"} size={20} />
      </button>
      {channel?.screenshare && voice.canIn(channel.id, "voice.screenshare") && (
        <button
          type="button"
          class={`icon-button icon-button--md${state.sharing ? " is-live" : ""}`}
          aria-label={state.sharing ? "Stop sharing your screen" : "Share your screen"}
          aria-pressed={state.sharing}
          title={state.sharing ? "Stop sharing your screen" : "Share your screen (up to 1080p)"}
          disabled={state.media !== "on"}
          onClick={() => void voice.setSharing(!state.sharing).catch((failure) => toastError("Couldn't share your screen", failure))}
        >
          <Icon name="cast" size={20} />
        </button>
      )}
      <button type="button" class="icon-button icon-button--md is-danger" aria-label="Disconnect from the server" title="Disconnect" onClick={() => void voice.disconnect()}>
        <Icon name="link_off" size={20} />
      </button>
    </div>
  );
}
