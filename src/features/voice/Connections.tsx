import { isTauri } from "@tauri-apps/api/core";
import { onLinux, onWindows } from "../../app/platform";
import { useEffect, useRef, useState } from "preact/hooks";
import { toastError } from "../../components/toast";
import { Dialog, errorMessage } from "../../components/ui";
import { addressOf, findBookmark, parseAddress, type Bookmark } from "../../services/voice/bookmarks";
import type { VoiceClient } from "../../services/voice/client";
import { isDeviceKeyFailure, resetConfirmText } from "../../services/voice/deviceReset";
import { PasswordNeeded, TrustNeeded } from "../../services/voice/types";
import type { ConnectAuth } from "./useVoiceUi";

/** Native voice ships on Windows (WASAPI) and Linux (PulseAudio/PipeWire). Keep browser UI previews available. */
export const voiceSupported = isTauri() ? onWindows || onLinux : Boolean(navigator.mediaDevices);

/**
 * Connects to a server by address. A self-signed server is shown by its
 * certificate fingerprint for the person to accept, once; a server whose
 * certificate changed since then is not connected to without saying so.
 * A saved server can start with a new certificate already trusted, or a
 * password, both from its connection pane.
 */
export function ConnectDialog({ voice, bookmark, auth, onClose, onConnected, onRemove }: {
  voice: VoiceClient;
  bookmark?: Bookmark;
  auth?: ConnectAuth;
  onClose: () => void;
  onConnected: () => void;
  /** Asks to remove the saved server this dialog could not connect to. */
  onRemove?: (bookmark: Bookmark) => void;
}) {
  const [address, setAddress] = useState(bookmark ? addressOf(bookmark) : "");
  const [password, setPassword] = useState(auth?.password ?? "");
  const [needsPassword, setNeedsPassword] = useState(false);
  const [trust, setTrust] = useState<TrustNeeded | null>(null);
  const [error, setError] = useState("");
  /** The failure was this computer's keys for the server: a reset is offered, then confirmed here. */
  const [keysFailed, setKeysFailed] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const [busy, setBusy] = useState(false);
  const live = useRef(true);
  const passwordField = useRef<HTMLInputElement>(null);
  useEffect(() => () => { live.current = false; }, []);
  // The password field appears once the server asks for one: it takes the focus.
  useEffect(() => {
    if (needsPassword) passwordField.current?.focus();
  }, [needsPassword]);

  async function connect(pin?: string) {
    const parsed = parseAddress(address);
    if (!parsed) {
      setError("Enter the server's address, such as voice.example.com or 203.0.113.10.");
      return;
    }
    setBusy(true);
    setError("");
    setKeysFailed(false);
    try {
      await voice.connect({ ...parsed, name: "", pin: pin ?? findBookmark(parsed)?.pin }, password || undefined);
      // Land in the default channel, as people expect from a voice server,
      // unless this account is already in voice on another device: joining
      // here would take voice from it.
      const landing = voice.state.channels.find((channel) => channel.isDefault);
      const inVoiceElsewhere = Boolean(voice.state.members.find((member) => member.id === voice.state.me?.id)?.channelId);
      if (landing && voice.state.service === "running" && !inVoiceElsewhere) {
        voice.join(landing.id).catch((failure) => toastError("Couldn't join the channel", failure));
      }
      if (live.current) onConnected();
    } catch (failure) {
      if (!live.current) return;
      if (failure instanceof TrustNeeded) setTrust(failure);
      else if (failure instanceof PasswordNeeded) {
        setTrust(null);
        setNeedsPassword(true);
        setError(failure.wrong ? failure.message : "");
      } else {
        setTrust(null);
        setError(errorMessage(failure));
        setKeysFailed(isDeviceKeyFailure(failure));
      }
    } finally {
      if (live.current) setBusy(false);
    }
  }

  /** The saved server at the typed address, when its certificate or identity stands in the way. */
  const parsedNow = parseAddress(address);
  const stuck = onRemove && parsedNow ? findBookmark(parsedNow) : undefined;
  const removeButton = stuck && (
    <button type="button" class="button button--ghost" disabled={busy} onClick={() => onRemove?.(stuck)}>Remove saved server</button>
  );

  // A saved server connects straight away.
  useEffect(() => {
    if (bookmark) void connect(auth?.pin);
  }, []);

  async function reset() {
    const parsed = parseAddress(address);
    if (!parsed) return;
    setBusy(true);
    setError("");
    try {
      await voice.resetDeviceKeys({ ...parsed, name: "", pin: findBookmark(parsed)?.pin });
      if (live.current) onConnected();
    } catch (failure) {
      if (!live.current) return;
      setConfirmReset(false);
      setError(errorMessage(failure));
      setKeysFailed(isDeviceKeyFailure(failure));
    } finally {
      if (live.current) setBusy(false);
    }
  }

  if (confirmReset) {
    const text = resetConfirmText(address);
    return (
      <Dialog
        key="reset"
        title={text.title}
        onClose={onClose}
        footer={(
          <>
            <button type="button" class="button button--ghost" disabled={busy} onClick={() => setConfirmReset(false)}>Back</button>
            <button type="button" class="button button--primary" disabled={busy} onClick={() => void reset()}>{busy ? "Resetting…" : text.label}</button>
          </>
        )}
      >
        <p class="dialog__text">{text.body}</p>
      </Dialog>
    );
  }

  if (trust) {
    return (
      <Dialog
        key="trust"
        title={trust.changed ? "This server's identity changed" : "Check this server's identity"}
        onClose={onClose}
        footer={(
          <>
            {trust.changed && removeButton}
            <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
            <button type="button" class="button button--primary" disabled={busy} onClick={() => void connect(trust.fingerprint)}>
              Trust and connect
            </button>
          </>
        )}
      >
        {trust.changed ? (
          <p class="dialog__text">
            <strong>{address}</strong> is presenting a different certificate from the one you trusted before. That
            happens when the server was reinstalled, and also when someone is intercepting the connection. Only
            continue if the server's owner confirms the new fingerprint. A reinstalled server is joined as a new one.
          </p>
        ) : (
          <p class="dialog__text">
            <strong>{address}</strong> uses its own certificate, so nobody else vouches for it. Ask the server's owner
            for the fingerprint shown in their web panel and check that it matches. You are asked this once per server.
          </p>
        )}
        <p class="fingerprint" aria-label="Certificate fingerprint">{trust.fingerprint}</p>
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
      </Dialog>
    );
  }

  return (
    <Dialog
      key="connect"
      title="Connect to a voice server"
      onClose={onClose}
      footer={(
        <>
          {error && !keysFailed && removeButton}
          <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
          <button type="submit" form="voice-connect" class="button button--primary" disabled={busy}>{busy ? "Connecting…" : "Connect"}</button>
        </>
      )}
    >
      <form id="voice-connect" class="voice-form" onSubmit={(event) => { event.preventDefault(); void connect(); }}>
        <div class="field">
          <label for="voice-address">Server address</label>
          <input
            id="voice-address"
            class="input input--lg"
            placeholder="voice.example.com or 203.0.113.10"
            autoComplete="off"
            spellcheck={false}
            value={address}
            onInput={(event) => setAddress(event.currentTarget.value)}
          />
        </div>
        {needsPassword && (
          <div class="field">
            <label for="voice-password">Server password</label>
            <input
              id="voice-password"
              class="input input--lg"
              type="password"
              ref={passwordField}
              autoComplete="off"
              value={password}
              onInput={(event) => setPassword(event.currentTarget.value)}
            />
          </div>
        )}
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
        {keysFailed && (
          <button type="button" class="button button--sm" onClick={() => setConfirmReset(true)}>Reset keys for this server</button>
        )}
        <p class="voice-form__hint">You connect as your Invid account. The server sees your name and picture, never your password or session.</p>
      </form>
    </Dialog>
  );
}
