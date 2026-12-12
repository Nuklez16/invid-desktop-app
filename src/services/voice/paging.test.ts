import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  AROUND_SIZE, firstUnread, holds, joinMessages, markTarget, openingRequest, PAGE_SIZE, unreadCount, windowOf, withLive, withNewer, withOlder,
  type Window,
} from './paging.ts';

const msg = (id: number, author = 2) => ({ id, author: { id: author } });
const range = (from: number, to: number, author = 2) => Array.from({ length: to - from + 1 }, (_, index) => msg(from + index, author));
const ids = (window: Window<{ id: number }>) => window.messages.map((message) => message.id);

test('pages join by id, oldest first, each message once with the later copy winning', () => {
  const joined = joinMessages([{ id: 3, v: 'old' }, { id: 1, v: 'a' }], [{ id: 3, v: 'new' }, { id: 2, v: 'b' }]);
  assert.deepEqual(joined, [{ id: 1, v: 'a' }, { id: 2, v: 'b' }, { id: 3, v: 'new' }]);
});

test('an older page joins the top and keeps the window at the present while under the cap', () => {
  const window = windowOf({ messages: range(51, 100), hasBefore: true, hasAfter: false });
  const next = withOlder(window, { messages: range(1, 50), hasBefore: false, hasAfter: true }, 250);
  assert.deepEqual(ids(next), range(1, 100).map((item) => item.id));
  assert.equal(next.hasBefore, false);
  assert.equal(next.hasAfter, false);
});

test('past the cap, scrolling up drops the newest and leaves the present', () => {
  const window = windowOf({ messages: range(201, 400), hasBefore: true, hasAfter: false });
  const next = withOlder(window, { messages: range(151, 200), hasBefore: true, hasAfter: true }, 220);
  assert.equal(next.messages.length, 220);
  assert.equal(next.messages[0].id, 151);
  assert.equal(next.messages.at(-1)!.id, 370);
  assert.equal(next.hasBefore, true);
  assert.equal(next.hasAfter, true);
});

test('past the cap, scrolling down drops the oldest; reaching the present clears hasAfter', () => {
  const window = windowOf({ messages: range(1, 200), hasBefore: false, hasAfter: true });
  const next = withNewer(window, { messages: range(201, 250), hasBefore: true, hasAfter: false }, 220);
  assert.equal(next.messages.length, 220);
  assert.equal(next.messages[0].id, 31);
  assert.equal(next.hasBefore, true);
  assert.equal(next.hasAfter, false);
});

test('a live message joins only a window at the present', () => {
  const present = windowOf({ messages: range(1, 10), hasBefore: false, hasAfter: false });
  const added = withLive(present, msg(11));
  assert.equal(added.added, true);
  assert.deepEqual(ids(added.window).at(-1), 11);
  assert.equal(withLive(added.window, msg(11)).added, false);

  const older = windowOf({ messages: range(1, 10), hasBefore: false, hasAfter: true });
  const skipped = withLive(older, msg(99));
  assert.equal(skipped.added, false);
  assert.equal(skipped.window, older);
});

test('live messages grow a window past the cap only a page before its oldest go', () => {
  let window = windowOf({ messages: range(1, 250), hasBefore: false, hasAfter: false });
  for (let id = 251; id <= 250 + PAGE_SIZE; id++) window = withLive(window, msg(id), 250).window;
  assert.equal(window.messages.length, 250 + PAGE_SIZE);
  assert.equal(window.hasBefore, false);
  window = withLive(window, msg(251 + PAGE_SIZE), 250).window;
  assert.equal(window.messages.length, 250);
  assert.equal(window.messages.at(-1)!.id, 251 + PAGE_SIZE);
  assert.equal(window.hasBefore, true);
});

test('opening asks around the read marker, or for the latest page without one', () => {
  assert.deepEqual(openingRequest(0), { limit: PAGE_SIZE });
  assert.deepEqual(openingRequest(42), { around: 42, limit: AROUND_SIZE });
});

test('the New messages line goes before the first message after the marker by someone else', () => {
  const messages = [msg(1), msg(2), msg(3, 7), msg(4), msg(5)];
  assert.equal(firstUnread(messages, 2, 7)?.id, 4);
  assert.equal(firstUnread(messages, 2, 9)?.id, 3);
  assert.equal(firstUnread(messages, 5, 9), null);
  assert.equal(firstUnread(messages, 0, 9), null);
  assert.equal(unreadCount(messages, 2, 7), 2);
  assert.equal(unreadCount(messages, 2, 9), 3);
});

test('marking read takes the newest message of a window at the present, when past the marker', () => {
  const present = windowOf({ messages: range(1, 5), hasBefore: false, hasAfter: false });
  assert.equal(markTarget(present, 3), 5);
  assert.equal(markTarget(present, 5), null);
  assert.equal(markTarget({ ...present, hasAfter: true }, 3), null);
  assert.equal(markTarget(windowOf({ messages: [], hasBefore: false, hasAfter: false }), 0), null);
  assert.equal(holds(present, 4), true);
  assert.equal(holds(present, 9), false);
});
