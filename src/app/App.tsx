import { isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import logo from "../assets/brand/logo.svg";
import { ContextMenuHost } from "../components/contextMenu";
import { toast, Toasts, toastError } from "../components/toast";
import { isAbort, Spinner } from "../components/ui";
import { Login } from "../features/auth/Login";
import { Messages } from "../features/messages/Messages";
import { Session, type SignedIn } from "../services/api/auth";
import { goOffline, unreadSummary, type UnreadSummary } from "../services/api/social";
import { endSentence, VoiceClient } from "../services/voice/client";
import { watchVoiceNotifications } from "../services/voice/notifier";
import { PokePopup } from "../features/voice/PokePopup";
import { requestVoiceJump } from "../features/voice/useVoiceUi";
import { Boot, type BootState } from "./Boot";
import { onQuitRequested, quitApp, setUnreadBadge, setVoiceActivity, type TrayVoice } from "./native";
import { announceNewMessage } from "./notify";
import { keepPresence } from "./presence";
import { loadPrefs, onPrefsChanged, savePrefs, type Prefs } from "./prefs";
import { TitleBar } from "./TitleBar";
import { runStartupUpdate, updatesSupported, type UpdateState } from "./updater";

const SUMMARY_POLL_MS = 20_000;
// Quitting waits this long for the server to hear the person has gone.
const QUIT_OFFLINE_MS = 2_000;

function Splash({ label }: { label: string }) {
  return (
    <div class="splash">
      <img src={logo} alt="" />
      <Spinner label={label} />
    </div>
  );
}

export function App() {
  const [boot, setBoot] = useState<BootState | null>({ phase: updatesSupported ? "checking" : "starting" });
  const [session, setSession] = useState<Session | null>(null);
  const [notice, setNotice] = useState("");
  // An update check asked for from the tray menu, once it finds something.
  const [manual, setManual] = useState<UpdateState | null>(null);
  const checking = useRef(false);
  const booting = useRef(true);
  booting.current = boot !== null;

  const expired = () => {
    setSession(null);
    setNotice("Your session expired. Log in again.");
  };

  async function start(update: boolean) {
    // Anything but "current" leaves the card up: the installer is taking
    // over, or the error state is waiting for a choice.
    if (update && (await runStartupUpdate(setBoot)) !== "current") return;
    setBoot({ phase: "starting" });
    setSession(await Session.restore(expired));
    setBoot(null);
  }

  useEffect(() => void start(updatesSupported), []);

  async function checkForUpdates() {
    if (!updatesSupported || checking.current || booting.current) return;
    checking.current = true;
    toast("Checking for updates");
    const result = await runStartupUpdate((state) => {
      if (state.phase !== "checking") setManual(state);
    }, true);
    checking.current = false;
    if (result === "available") {
      setManual(null);
      toast("Update available", "Quit and reopen Invid to upgrade safely.");
    }
    if (result === "current") {
      setManual(null);
      toast("You're up to date", `Invid Desktop v${__APP_VERSION__} is the latest version.`);
    }
  }

  useEffect(() => {
    if (!isTauri()) return undefined;
    const off = listen("check-updates", () => void checkForUpdates());
    return () => void off.then((unlisten) => unlisten(), () => undefined);
  }, []);

  // Signed out, nobody is online to take offline, so Quit exits at once.
  useEffect(() => (session ? undefined : onQuitRequested(quitApp)), [session]);

  /** Throws when the sign-in can't start a session, for Login to show and allow a retry. */
  function signedIn(auth: SignedIn, remember: boolean) {
    setSession(new Session(auth, remember, expired));
    setNotice("");
  }

  return (
    <div class="app">
      {session ? (
        <Workspace key={session.user.id} session={session} onSignedOut={() => setSession(null)} />
      ) : (
        <>
          <TitleBar />
          {boot
            ? <Boot state={boot} onRetry={() => void start(true)} onSkip={() => void start(false)} />
            : <Login key={notice} notice={notice} onSignedIn={signedIn} />}
        </>
      )}
      {manual && (
        <div class="update-overlay">
          <Boot state={manual} onRetry={() => void checkForUpdates()} onSkip={() => setManual(null)} />
        </div>
      )}
      <Toasts />
      <ContextMenuHost />
    </div>
  );
}

function Workspace({ session, onSignedOut }: { session: Session; onSignedOut: () => void }) {
  const [summary, setSummary] = useState<UnreadSummary>({ messagesUnread: 0, notificationsUnread: 0 });
  const [ready, setReady] = useState(false);
  const [prefs, setPrefs] = useState<Prefs>(loadPrefs);
  const [home, setHome] = useState(0);
  // The voice server connection belongs to the signed-in session and outlives
  // whichever screen is showing.
  const voice = useMemo(() => new VoiceClient(session), [session]);
  const [voiceOpen, setVoiceOpen] = useState(0);
  const [mode, setMode] = useState<"messages" | "voice">("messages");
  const prefsRef = useRef(prefs);
  prefsRef.current = prefs;
  const modeRef = useRef(mode);
  modeRef.current = mode;
  const seen = useRef<number | null>(null);
  useEffect(() => onPrefsChanged(setPrefs), []);
  const refresh = useRef<() => void>(() => undefined);

  useEffect(() => {
    const view = new AbortController();
    refresh.current = () => {
      unreadSummary(session, view.signal).then((next) => {
        if (seen.current !== null && next.messagesUnread > seen.current) {
          void announceNewMessage(session, prefsRef.current, view.signal);
        }
        seen.current = next.messagesUnread;
        setSummary(next);
      }, (failure) => {
        if (!isAbort(failure)) console.warn("Unread summary failed", failure);
      });
    };
    refresh.current();
    // Suspend background requests during an outage. Refresh immediately
    // when connectivity returns without changing explicit user requests.
    const refreshOnline = () => { if (navigator.onLine) refresh.current(); };
    window.addEventListener("online", refreshOnline);
    const poll = setInterval(refreshOnline, SUMMARY_POLL_MS);
    const stopPresence = keepPresence(session);
    return () => {
      view.abort();
      clearInterval(poll);
      window.removeEventListener("online", refreshOnline);
      stopPresence();
    };
  }, [session]);

  useEffect(() => {
    voice.onNotice = (title, message) => toast(title, message);
    // Back to the server and voice channel the app closed in, or the server
    // chosen to connect to on startup. Voice is native: only in the app.
    if (isTauri()) void voice.connectOnStartup();
    return () => {
      // Kept for the next launch: signing out disconnects on purpose first.
      void voice.dispose();
    };
  }, [voice]);

  // A connection that ends for good (kicked, banned, given up…) while Voice
  // mode is out of sight is said in a toast too; the server's page keeps it.
  // Watched here rather than through useVoice, so the workspace doesn't
  // re-render on every voice change.
  useEffect(() => {
    let was = voice.state.ended;
    return voice.subscribe(() => {
      const ended = voice.state.ended;
      if (ended && !was && modeRef.current !== "voice") toast(ended.server.name || "Voice server", endSentence(ended), true);
      was = ended;
    });
  }, [voice]);

  // Voice-server notifications: their own settings, sound and click-through,
  // apart from Invid.au's (never the unread summary, bell or taskbar badge).
  useEffect(() => watchVoiceNotifications(voice, (channelId, messageId) => {
    requestVoiceJump(channelId, messageId);
    setVoiceOpen((count) => count + 1);
  }), [voice]);

  // Quit drops the person offline straight away. A crash or a sleeping
  // computer leaves the platform to notice the heartbeats have stopped.
  useEffect(() => onQuitRequested(() => {
    // Not disconnect(): the next launch goes back to this server and channel.
    void voice.suspend();
    void goOffline(session, QUIT_OFFLINE_MS).catch(() => undefined).then(quitApp);
  }), [session]);

  useEffect(() => {
    setUnreadBadge(summary.messagesUnread);
  }, [summary.messagesUnread]);

  useEffect(() => {
    let last: TrayVoice | undefined;
    const sync = () => {
      const state = voice.state;
      let next: TrayVoice = "off";
      if (state.phase === "connected" && state.channelId && state.media === "on" && state.voiceSecured) {
        if (state.deafened) next = "deafened";
        else if (state.muted || state.pushMuted || state.testingMic || !voice.maySpeak()) next = "muted";
        else next = state.localSpeaking ? "speaking" : "silent";
      }
      if (next !== last) setVoiceActivity(next);
      last = next;
    };
    sync();
    const stop = voice.subscribe(sync);
    return () => {
      stop();
      setVoiceActivity("off");
      setUnreadBadge(0);
    };
  }, [voice]);

  async function signOut() {
    try {
      await voice.disconnect();
      await goOffline(session).catch(() => undefined);
      await session.signOut();
      onSignedOut();
    } catch (failure) {
      toastError("Couldn't sign out", failure);
    }
  }

  return (
    <>
      <TitleBar
        session={ready ? session : undefined}
        summary={summary}
        onHome={() => setHome(home + 1)}
        onSummaryChanged={() => refresh.current()}
        mode={mode}
        voice={voice}
        onOpenVoice={() => setVoiceOpen(voiceOpen + 1)}
      />
      {!ready && <Splash label="Loading messages" />}
      <Messages
        session={session}
        hidden={!ready}
        home={home}
        voice={voice}
        voiceOpen={voiceOpen}
        onMode={setMode}
        prefs={prefs}
        onPrefs={(next) => { setPrefs(next); savePrefs(next); }}
        onReady={() => setReady(true)}
        onUnreadChanged={() => refresh.current()}
        onSignOut={signOut}
      />
      <PokePopup voice={voice} />
    </>
  );
}
