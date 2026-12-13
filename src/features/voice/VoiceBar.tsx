import { useEffect, useRef, useState } from "preact/hooks";
import { voiceStatusLabel } from "./ChannelHeader";
import { ScreenShareMenu } from "./ScreenShareMenu";
import { toastError } from "../../components/toast";
import { Icon, OffIcon, useDismiss } from "../../components/ui";
import { serverLabel, useVoice, type VoiceClient } from "../../services/voice/client";

/**
 * The voice controls above the account bar, there for as long as a server is
 * connected so mute and disconnect are one click away from any screen. Screen
 * sharing and Disconnect are in its options menu.
 */
export function VoiceBar({ voice, onOpen }: { voice: VoiceClient; onOpen: () => void }) {
  const state = useVoice(voice);
  const [menu, setMenu] = useState(false);
  const [sharePanel, setSharePanel] = useState(false);
  const menuBox = useRef<HTMLDivElement>(null);
  const more = useRef<HTMLButtonElement>(null);
  useDismiss(menu, () => setMenu(false), menuBox, more);

  const channel = state.channels.find((item) => item.id === state.channelId);
  const canShare = Boolean(channel?.screenshare && voice.canIn(channel.id, "voice.screenshare"));

  // Leaving the channel or disconnecting closes the menu and the popover.
  useEffect(() => {
    if (channel && canShare) return;
    setSharePanel(false);
    if (!channel) setMenu(false);
  }, [channel?.id, canShare]);

  // The toggle_share hotkey asks for the popover, so a source is picked first.
  const prompt = useRef(state.sharePrompt);
  useEffect(() => {
    if (state.sharePrompt === prompt.current) return;
    prompt.current = state.sharePrompt;
    if (canShare && state.media === "on") {
      setMenu(false);
      setSharePanel(true);
    }
  }, [state.sharePrompt]);

  useEffect(() => {
    if (menu) menuBox.current?.querySelector<HTMLElement>("button:not(:disabled)")?.focus();
  }, [menu]);

  // After reconnecting gave up, the bar stays until Disconnect or the pane is closed.
  const lost = state.phase === "idle" && state.ended?.kind === "gave_up";
  if (state.phase === "idle" && !lost) return null;

  const inVoice = Boolean(channel);
  // Connected, but the server's voice service is down: text still works.
  const voiceOff = state.phase === "connected" && state.service !== "running";
  const waiting = state.phase !== "connected" || voiceOff || state.media === "connecting" || state.media === "reconnecting";
  // Voice went to another of this person's devices (voice.elsewhere).
  const elsewhere = !channel && state.phase === "connected" ? state.channels.find((item) => item.id === state.voiceElsewhere) : undefined;
  const reconnect = state.reconnect;
  const where = lost ? "Connection lost" : reconnect ? (reconnect.offline ? "No internet" : reconnect.restarting !== null && reconnect.attempt === 1 ? "Restarting…" : "Reconnecting…")
    : state.phase === "connecting" ? "Connecting…"
      : voiceOff ? "Voice is offline"
        : channel ? channel.name : elsewhere ? "Voice is on your other device" : "Not in a channel";
  const serverMuted = Boolean(state.me?.serverMuted);
  const server = serverLabel(state);

  return (
    <div class="voicebar" role="group" aria-label="Voice">
      <button type="button" class="voicebar__where" title={`Open ${server}`} onClick={onOpen}>
        <span class={`voicebar__icon${lost ? " is-lost" : waiting ? " is-waiting" : inVoice && state.media === "on" ? " is-on" : ""}`} title={inVoice ? voiceStatusLabel(state) : undefined}>
          <Icon name="graphic_eq" size={20} />
        </span>
        {/* The channel header no longer says "Voice connected"; screen readers hear it here. */}
        <span class="visually-hidden" role="status">{inVoice ? voiceStatusLabel(state) : ""}</span>
        <strong class="voicebar__name">{where}</strong>
        {/* The server is only in the tooltip on screen; screen readers still hear it. */}
        <span class="visually-hidden">{elsewhere ? `${elsewhere.name} · ${server}` : server}</span>
        {state.share && <span class="voicebar__live" title="You're sharing your screen">Live</span>}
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
        disabled={serverMuted || lost}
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
        disabled={lost}
        onClick={() => voice.setDeafened(!state.deafened)}
      >
        {state.deafened ? <OffIcon name="headphones" size={20} /> : <Icon name="headphones" size={20} />}
      </button>
      <button
        ref={more}
        type="button"
        class={`icon-button icon-button--md${menu ? " is-active" : ""}`}
        aria-label="More voice options"
        title="More voice options"
        aria-haspopup="menu"
        aria-expanded={menu}
        onClick={() => {
          setSharePanel(false);
          setMenu(!menu);
        }}
      >
        <Icon name="more_horiz" size={20} />
      </button>
      {menu && (
        <div ref={menuBox} class="popover menu voicebar__menu" role="menu" aria-label="Voice options">
          {canShare && !lost && (
            <>
              <button
                type="button"
                role="menuitem"
                class={`menu__item${state.share ? " is-live" : ""}`}
                disabled={state.media !== "on"}
                title={state.media !== "on" ? "Voice isn't connected yet" : undefined}
                onClick={() => {
                  setMenu(false);
                  setSharePanel(true);
                }}
              >
                <Icon name="cast" size={18} />{state.share ? "Screen share (live)" : "Share your screen"}
              </button>
              <span class="menu__rule" role="separator" />
            </>
          )}
          <button
            type="button"
            role="menuitem"
            class="menu__item is-danger"
            onClick={() => {
              setMenu(false);
              void voice.disconnect();
            }}
          >
            <Icon name="link_off" size={18} />Disconnect
          </button>
        </div>
      )}
      {sharePanel && <ScreenShareMenu voice={voice} state={state} anchor={more} onClose={() => setSharePanel(false)} />}
    </div>
  );
}
