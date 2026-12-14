import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Session } from "../services/api/auth";
import { heartbeat } from "../services/api/social";

const HEARTBEAT_MS = 60_000;
const CHECK_MS = 5_000;
// Input since about the last heartbeat counts as active. The platform turns a
// person idle once its own idle period passes with no active heartbeat, so
// the length of that period is the platform's and never set here.
const ACTIVE_WITHIN_MS = HEARTBEAT_MS + CHECK_MS;

const INPUT_EVENTS = ["pointerdown", "pointermove", "keydown", "wheel"] as const;

/** Time since the last keyboard or mouse input anywhere on the computer. */
export async function systemIdleMs(): Promise<number | null> {
  if (!isTauri()) return null;
  const idle = await invoke<number | null>("system_idle_ms").catch(() => null);
  return typeof idle === "number" ? idle : null;
}

/**
 * Keeps the signed-in person's presence up to date for as long as the app
 * runs, window open or in the tray: online while they use the computer, idle
 * once they stop. Returns the function that stops it.
 */
export function keepPresence(session: Session): () => void {
  // Where the system can't report idle time, input in this window stands in.
  let lastInput = Date.now();
  const sawInput = () => { lastInput = Date.now(); };
  INPUT_EVENTS.forEach((type) => window.addEventListener(type, sawInput, { passive: true, capture: true }));

  let stopped = false;
  let sentAt = 0;
  let sentActive = true;
  let busy = false;

  async function check() {
    if (busy) return;
    busy = true;
    try {
      const idle = (await systemIdleMs()) ?? Date.now() - lastInput;
      if (stopped || !navigator.onLine) return;
      const active = idle < ACTIVE_WITHIN_MS;
      // On time, or early for someone who has just come back to the computer.
      const due = Date.now() - sentAt >= HEARTBEAT_MS;
      const returned = !sentActive && idle < CHECK_MS * 2;
      if (!due && !returned) return;
      sentAt = Date.now();
      sentActive = active;
      await heartbeat(session, active).catch(() => undefined);
    } finally {
      busy = false;
    }
  }

  const resume = () => {
    sentAt = 0;
    void check();
  };
  window.addEventListener("online", resume);
  void check();
  const timer = setInterval(() => void check(), CHECK_MS);
  return () => {
    stopped = true;
    clearInterval(timer);
    window.removeEventListener("online", resume);
    INPUT_EVENTS.forEach((type) => window.removeEventListener(type, sawInput, { capture: true }));
  };
}
