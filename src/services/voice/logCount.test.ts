import { test } from "node:test";
import assert from "node:assert/strict";
import { logRead, newInLog } from "./logCount.ts";

const log = [{ seq: 1 }, { seq: 2 }, { seq: 3 }];
const closed = { open: false, muted: false };

test("counts the entries after the last one seen", () => {
  assert.equal(newInLog(log, 0, closed), 3);
  assert.equal(newInLog(log, 2, closed), 1);
  assert.equal(newInLog(log, 3, closed), 0);
  assert.equal(newInLog([], 0, closed), 0);
});

test("an open log counts nothing and is read", () => {
  assert.equal(newInLog(log, 0, { open: true, muted: false }), 0);
  assert.equal(logRead({ open: true, muted: false }), true);
});

test("a muted log counts nothing and is read, even what came before muting", () => {
  assert.equal(newInLog(log, 1, { open: false, muted: true }), 0);
  assert.equal(logRead({ open: false, muted: true }), true);
  assert.equal(logRead(closed), false);
});
