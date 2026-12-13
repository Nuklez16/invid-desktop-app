import assert from "node:assert/strict";
import { test } from "node:test";
import { OFFLINE_RETRY_MS, Retries, RETRY_LIMIT, RETRY_MS, type Clock, type RetryStatus } from "./reconnect.ts";

/** A clock whose timers run only when the test moves time on. */
function fakeClock() {
  let now = 1_000_000;
  let next = 1;
  const timers = new Map<number, { at: number; run: () => void }>();
  const clock: Clock = {
    now: () => now,
    setTimeout: (run, ms) => {
      const id = next++;
      timers.set(id, { at: now + ms, run });
      return id;
    },
    clearTimeout: (id) => void timers.delete(id as number),
  };
  return {
    clock,
    get pending() {
      return timers.size;
    },
    /** Moves time on by `ms`, running the timers that fall due. */
    advance(ms: number) {
      const until = now + ms;
      for (;;) {
        const due = [...timers.entries()].filter(([, timer]) => timer.at <= until).sort((a, b) => a[1].at - b[1].at)[0];
        if (!due) break;
        timers.delete(due[0]);
        now = due[1].at;
        due[1].run();
      }
      now = until;
    },
  };
}

function setup(offline = false) {
  const time = fakeClock();
  let attempts = 0;
  const seen: (RetryStatus | null)[] = [];
  const retries = new Retries({ attempt: () => void attempts++, changed: (status) => void seen.push(status) }, time.clock);
  retries.begin(offline);
  return { time, retries, seen, get attempts() { return attempts; } };
}

test("attempts wait 2 s, 5 s, 10 s and then 30 s each, counting from 1", () => {
  const run = setup();
  assert.deepEqual(run.retries.current, { attempt: 1, trying: false, nextAt: 1_002_000, waitMs: 2_000, offline: false });
  run.time.advance(1_999);
  assert.equal(run.attempts, 0);
  run.time.advance(1);
  assert.equal(run.attempts, 1);
  assert.deepEqual(run.retries.current, { attempt: 1, trying: true, nextAt: null, waitMs: null, offline: false });

  const waits: number[] = [];
  for (let attempt = 2; attempt <= 6; attempt++) {
    assert.equal(run.retries.failed(), true);
    const status = run.retries.current!;
    assert.equal(status.attempt, attempt);
    assert.equal(status.trying, false);
    waits.push(status.waitMs!);
    run.time.advance(status.waitMs!);
    assert.equal(run.attempts, attempt);
  }
  assert.deepEqual(waits, [RETRY_MS[1], RETRY_MS[2], 30_000, 30_000, 30_000]);
});

test(`reconnecting stops after ${RETRY_LIMIT} failed attempts`, () => {
  const run = setup();
  for (let attempt = 1; attempt < RETRY_LIMIT; attempt++) {
    run.time.advance(30_000);
    assert.equal(run.retries.failed(), true);
  }
  run.time.advance(30_000);
  assert.equal(run.attempts, RETRY_LIMIT);
  assert.equal(run.retries.current!.attempt, RETRY_LIMIT);
  assert.equal(run.retries.failed(), false);
  assert.equal(run.retries.current, null);
  assert.equal(run.seen.at(-1), null);
  assert.equal(run.time.pending, 0);
  // Nothing more happens, whatever is asked.
  run.retries.retryNow();
  run.time.advance(60_000);
  assert.equal(run.attempts, RETRY_LIMIT);
});

test("retry now starts the waiting attempt at once and cancels its timer; it does nothing while one runs", () => {
  const run = setup();
  run.retries.retryNow();
  assert.equal(run.attempts, 1);
  assert.equal(run.time.pending, 0);
  assert.equal(run.retries.current!.trying, true);
  run.retries.retryNow();
  assert.equal(run.attempts, 1);
  // It counts like any other attempt.
  run.retries.failed();
  assert.equal(run.retries.current!.attempt, 2);
  assert.equal(run.retries.current!.waitMs, RETRY_MS[1]);
});

test("offline runs an uncounted attempt every 30 s, and coming online runs the same attempt at once", () => {
  const run = setup();
  run.time.advance(2_000);
  run.retries.failed();
  assert.equal(run.retries.current!.attempt, 2);

  run.retries.setOffline(true);
  assert.deepEqual(run.retries.current, { attempt: 2, trying: false, nextAt: null, waitMs: null, offline: true });
  assert.equal(OFFLINE_RETRY_MS, 30_000);
  run.time.advance(OFFLINE_RETRY_MS - 1);
  assert.equal(run.attempts, 1);
  run.time.advance(1);
  assert.equal(run.attempts, 2);
  assert.equal(run.retries.current!.trying, true);
  // Many failures offline, and the count stays where it was.
  for (let index = 0; index < RETRY_LIMIT + 5; index++) {
    assert.equal(run.retries.failed(), true);
    assert.deepEqual(run.retries.current, { attempt: 2, trying: false, nextAt: null, waitMs: null, offline: true });
    run.time.advance(OFFLINE_RETRY_MS);
  }
  assert.equal(run.attempts, RETRY_LIMIT + 7);
  run.retries.failed();

  run.retries.setOffline(false);
  assert.equal(run.attempts, RETRY_LIMIT + 8);
  assert.deepEqual(run.retries.current, { attempt: 2, trying: true, nextAt: null, waitMs: null, offline: false });
});

test("a connection lost while offline waits at attempt 1, trying uncounted every 30 s", () => {
  const run = setup(true);
  assert.deepEqual(run.retries.current, { attempt: 1, trying: false, nextAt: null, waitMs: null, offline: true });
  run.time.advance(OFFLINE_RETRY_MS - 1);
  assert.equal(run.attempts, 0);
  run.time.advance(1);
  assert.equal(run.attempts, 1);
  run.retries.failed();
  assert.equal(run.retries.current!.attempt, 1);
  run.retries.setOffline(false);
  assert.equal(run.attempts, 2);
  assert.equal(run.retries.current!.attempt, 1);
});

test("trying now while offline runs an attempt that does not count when it fails", () => {
  const run = setup(true);
  for (let index = 0; index < RETRY_LIMIT + 5; index++) {
    run.retries.retryNow();
    assert.equal(run.retries.current!.trying, true);
    assert.equal(run.retries.failed(), true);
  }
  assert.equal(run.attempts, RETRY_LIMIT + 5);
  assert.deepEqual(run.retries.current, { attempt: 1, trying: false, nextAt: null, waitMs: null, offline: true });
  assert.equal(run.time.pending, 1);
});

test("an attempt running when the computer goes offline is not counted when it fails", () => {
  const run = setup();
  run.time.advance(2_000);
  run.retries.setOffline(true);
  assert.equal(run.retries.current!.trying, true);
  run.retries.failed();
  assert.deepEqual(run.retries.current, { attempt: 1, trying: false, nextAt: null, waitMs: null, offline: true });
  // Back online with nothing running: the same attempt runs now.
  run.retries.setOffline(false);
  assert.equal(run.attempts, 2);
});

test("coming online while an offline attempt runs leaves it running, and its failure still does not count", () => {
  const run = setup(true);
  run.retries.retryNow();
  run.retries.setOffline(false);
  assert.equal(run.attempts, 1);
  run.retries.failed();
  assert.equal(run.retries.current!.attempt, 1);
  assert.equal(run.retries.current!.waitMs, RETRY_MS[0]);
});

test("stop cancels the waiting attempt; begin starts over from attempt 1", () => {
  const run = setup();
  run.time.advance(2_000);
  run.retries.failed();
  run.retries.stop();
  assert.equal(run.retries.current, null);
  assert.equal(run.time.pending, 0);
  run.time.advance(60_000);
  assert.equal(run.attempts, 1);
  run.retries.begin(false);
  assert.equal(run.retries.current!.attempt, 1);
  assert.equal(run.retries.current!.waitMs, RETRY_MS[0]);
  assert.equal(run.time.pending, 1);
});

test("a failure reported after stopping is ignored", () => {
  const run = setup();
  run.retries.stop();
  assert.equal(run.retries.failed(), false);
  assert.equal(run.retries.current, null);
});
