import assert from "node:assert/strict";
import { test } from "node:test";
import { countLiveReply } from "./threads.ts";
import type { Thread } from "./types.ts";

const thread: Thread = {
  id: "raid", kind: "thread", name: "Friday", parentId: "plans", originId: 42,
  creatorId: 1, archived: false, locked: false, createdAt: 10, count: 2, lastAt: 20,
};

test("a parent summary already includes replies still being decrypted", () => {
  assert.equal(countLiveReply(thread, 20), thread);
  assert.equal(countLiveReply(thread, 19), thread);
  assert.deepEqual(countLiveReply(thread, 21), { ...thread, count: 3, lastAt: 21 });
});

test("standalone threads count distinct simultaneous messages without a parent update", () => {
  const standalone = { ...thread, originId: null, lastAt: null, count: 0 };
  const first = countLiveReply(standalone, 20);
  assert.deepEqual(countLiveReply(first, 20), { ...standalone, count: 2, lastAt: 20 });
});
