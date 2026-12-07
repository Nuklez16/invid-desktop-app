import { useEffect, useRef, useState } from "preact/hooks";
import logo from "../assets/brand/logo.svg";
import { Toasts, toastError } from "../components/toast";
import { isAbort, Spinner } from "../components/ui";
import { Login } from "../features/auth/Login";
import { Messages } from "../features/messages/Messages";
import { Session, type SignedIn } from "../services/api/auth";
import { goOffline, heartbeat, unreadSummary, type UnreadSummary } from "../services/api/social";
import { loadPrefs, playMessageSound, savePrefs, type Prefs } from "./prefs";
import { setUnreadBadge } from "./native";
import { TitleBar } from "./TitleBar";
import { applyStartupUpdate } from "./updater";

const SUMMARY_POLL_MS = 20_000;
const HEARTBEAT_MS = 60_000;

function Splash({ label }: { label: string }) {
  return (
    <div class="splash">
      <img src={logo} alt="" />
      <Spinner label={label} />
    </div>
  );
}

export function App() {
  const [starting, setStarting] = useState("Starting");
  const [session, setSession] = useState<Session | null>(null);
  const [notice, setNotice] = useState("");

  const expired = () => {
    setSession(null);
    setNotice("Your session expired. Log in again.");
  };

  useEffect(() => {
    void (async () => {
      if (await applyStartupUpdate(setStarting)) return;
      setSession(await Session.restore(expired));
      setStarting("");
    })();
  }, []);

  function signedIn(auth: SignedIn, remember: boolean) {
    try {
      setSession(new Session(auth, remember, expired));
      setNotice("");
    } catch (failure) {
      toastError("Couldn't log in", failure);
    }
  }

  return (
    <div class="app">
      {session ? (
        <Workspace key={session.user.id} session={session} onSignedOut={() => setSession(null)} />
      ) : (
        <>
          <TitleBar />
          {starting ? <Splash label={starting} /> : <Login key={notice} notice={notice} onSignedIn={signedIn} />}
        </>
      )}
      <Toasts />
    </div>
  );
}

function Workspace({ session, onSignedOut }: { session: Session; onSignedOut: () => void }) {
  const [summary, setSummary] = useState<UnreadSummary>({ messagesUnread: 0, notificationsUnread: 0 });
  const [ready, setReady] = useState(false);
  const [prefs, setPrefs] = useState<Prefs>(loadPrefs);
  const [home, setHome] = useState(0);
  const prefsRef = useRef(prefs);
  prefsRef.current = prefs;
  const seen = useRef<number | null>(null);
  const refresh = useRef<() => void>(() => undefined);

  useEffect(() => {
    const view = new AbortController();
    refresh.current = () => {
      unreadSummary(session, view.signal).then((next) => {
        if (seen.current !== null && next.messagesUnread > seen.current) playMessageSound(prefsRef.current);
        seen.current = next.messagesUnread;
        setSummary(next);
      }, (failure) => {
        if (!isAbort(failure)) console.warn("Unread summary failed", failure);
      });
    };
    refresh.current();
    const beat = () => void heartbeat(session).catch(() => undefined);
    beat();
    const timers = [setInterval(() => refresh.current(), SUMMARY_POLL_MS), setInterval(beat, HEARTBEAT_MS)];
    return () => {
      view.abort();
      timers.forEach(clearInterval);
    };
  }, [session]);

  const hasUnread = summary.messagesUnread > 0;
  useEffect(() => {
    setUnreadBadge(hasUnread);
    return () => setUnreadBadge(false);
  }, [hasUnread]);

  async function signOut() {
    try {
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
      />
      {!ready && <Splash label="Loading messages" />}
      <Messages
        session={session}
        hidden={!ready}
        home={home}
        prefs={prefs}
        onPrefs={(next) => { setPrefs(next); savePrefs(next); }}
        onReady={() => setReady(true)}
        onUnreadChanged={() => refresh.current()}
        onSignOut={signOut}
      />
    </>
  );
}
