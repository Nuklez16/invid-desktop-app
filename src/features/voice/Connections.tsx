import { useEffect, useRef, useState } from "preact/hooks";
import { openMenu } from "../../components/contextMenu";
import { toastError } from "../../components/toast";
import { Dialog, errorMessage, Icon, useDismiss } from "../../components/ui";
import { addressOf, findBookmark, loadBookmarks, parseAddress, removeBookmark, type Bookmark } from "../../services/voice/bookmarks";
import { serverLabel, useVoice, type VoiceClient } from "../../services/voice/client";
import { PasswordNeeded, TrustNeeded } from "../../services/voice/types";

/** Voice needs WebRTC, which the Windows WebView has and Linux's does not. */
export const voiceSupported = typeof RTCPeerConnection === "function" && Boolean(navigator.mediaDevices);

interface Props {
  voice: VoiceClient;
  /** Shows the server in the main area. */
  onOpen: () => void;
}

/** The title bar's Connections menu: connect, saved servers, disconnect. */
export function Connections({ voice, onOpen }: Props) {
  const state = useVoice(voice);
  const [open, setOpen] = useState(false);
  const [dialog, setDialog] = useState<{ bookmark?: Bookmark } | null>(null);
  const [saved, setSaved] = useState<Bookmark[]>([]);
  useDismiss(open, () => setOpen(false));
  useEffect(() => {
    if (open) setSaved(loadBookmarks());
  }, [open]);

  const live = state.phase !== "idle";
  const pick = (action: () => void) => () => {
    setOpen(false);
    action();
  };

  return (
    <div class="popover-anchor" data-popover>
      <button
        type="button"
        class={`tool${open ? " is-open" : ""}${live ? " is-live" : ""}`}
        aria-label="Connections"
        aria-expanded={open}
        aria-haspopup="menu"
        title="Connections"
        onClick={() => setOpen(!open)}
      >
        <Icon name="lan" />
        {live && <span class={`tool__dot${state.phase === "connected" ? "" : " tool__dot--waiting"}`} />}
      </button>
      {open && (
        <div class="popover connections" role="menu" aria-label="Connections">
          {live ? (
            <>
              <div class="connections__current">
                <span class="overline">{state.phase === "connected" ? "Connected to" : "Connecting to"}</span>
                <strong>{serverLabel(state)}</strong>
              </div>
              <div class="menu">
                <button type="button" role="menuitem" class="menu__item" onClick={pick(onOpen)}>
                  <Icon name="forum" size={18} />Open server
                </button>
                <button type="button" role="menuitem" class="menu__item is-danger" onClick={pick(() => void voice.disconnect())}>
                  <Icon name="link_off" size={18} />Disconnect
                </button>
              </div>
            </>
          ) : (
            <div class="menu">
              <button type="button" role="menuitem" class="menu__item" onClick={pick(() => setDialog({}))}>
                <Icon name="add" size={18} />Connect
              </button>
              {saved.length > 0 && <span class="menu__rule" />}
              {saved.length > 0 && <p class="connections__label overline">Saved servers</p>}
              {saved.map((bookmark) => (
                <button
                  type="button"
                  role="menuitem"
                  key={addressOf(bookmark)}
                  class="menu__item connections__saved"
                  onClick={pick(() => setDialog({ bookmark }))}
                  onContextMenu={(event) => openMenu(event, [{
                    icon: "delete",
                    label: "Remove from saved servers",
                    danger: true,
                    run: () => {
                      removeBookmark(bookmark);
                      setSaved(loadBookmarks());
                    },
                  }])}
                >
                  <Icon name="dns" size={18} />
                  <span><strong>{bookmark.name || addressOf(bookmark)}</strong><small>{addressOf(bookmark)}</small></span>
                </button>
              ))}
            </div>
          )}
        </div>
      )}
      {dialog && (
        <ConnectDialog
          voice={voice}
          bookmark={dialog.bookmark}
          onClose={() => setDialog(null)}
          onConnected={() => {
            setDialog(null);
            onOpen();
          }}
        />
      )}
    </div>
  );
}

/**
 * Connects to a server by address. A self-signed server is shown by its
 * certificate fingerprint for the person to accept, once; a server whose
 * certificate changed since then is not connected to without saying so.
 */
function ConnectDialog({ voice, bookmark, onClose, onConnected }: {
  voice: VoiceClient;
  bookmark?: Bookmark;
  onClose: () => void;
  onConnected: () => void;
}) {
  const [address, setAddress] = useState(bookmark ? addressOf(bookmark) : "");
  const [password, setPassword] = useState("");
  const [needsPassword, setNeedsPassword] = useState(false);
  const [trust, setTrust] = useState<TrustNeeded | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const live = useRef(true);
  useEffect(() => () => { live.current = false; }, []);

  async function connect(pin?: string) {
    const parsed = parseAddress(address);
    if (!parsed) {
      setError("Enter the server's address, such as voice.example.com or 203.0.113.10.");
      return;
    }
    setBusy(true);
    setError("");
    try {
      await voice.connect({ ...parsed, name: "", pin: pin ?? findBookmark(parsed)?.pin }, password || undefined);
      // Land in the default channel, as people expect from a voice server.
      const landing = voice.state.channels.find((channel) => channel.isDefault);
      if (landing && voice.state.service === "running") {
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
      }
    } finally {
      if (live.current) setBusy(false);
    }
  }

  // A saved server connects straight away.
  useEffect(() => {
    if (bookmark) void connect();
  }, []);

  if (trust) {
    return (
      <Dialog
        title={trust.changed ? "This server's identity changed" : "Check this server's identity"}
        onClose={onClose}
        footer={(
          <>
            <button type="button" class="button button--ghost" onClick={onClose}>Cancel</button>
            <button type="button" class="button button--primary" disabled={busy} onClick={() => void connect(trust.fingerprint)}>
              {trust.changed ? "Trust the new identity" : "Trust and connect"}
            </button>
          </>
        )}
      >
        {trust.changed ? (
          <p class="dialog__text">
            <strong>{address}</strong> is presenting a different certificate from the one you trusted before. That
            happens when the server was reinstalled, and also when someone is intercepting the connection. Only
            continue if the server's owner confirms the new fingerprint.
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
      title="Connect to a voice server"
      onClose={onClose}
      footer={(
        <>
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
            autoFocus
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
              autoFocus
              autoComplete="off"
              value={password}
              onInput={(event) => setPassword(event.currentTarget.value)}
            />
          </div>
        )}
        {error && <div class="alert alert--danger" role="alert">{error}</div>}
        <p class="voice-form__hint">You connect as your Invid account. The server sees your name and picture, never your password or session.</p>
      </form>
    </Dialog>
  );
}
