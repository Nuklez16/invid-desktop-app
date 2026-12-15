import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reconcile, type PublicBookmark } from './sync.ts';

const home = { serverId: 'home-server-id-0001', name: 'Home', host: 'home.example', port: 9987 };
const work = { serverId: 'work-server-id-0001', name: 'Work', host: 'work.example', port: 9000 };

/** A site holding `rows`, recording every write. */
function site(rows: PublicBookmark[]) {
  const writes: string[] = [];
  const call = async (path: string, body?: object, method?: string) => {
    if (!method || method === 'GET') return { bookmarks: rows.map((row) => ({ ...row })) };
    const id = path.split('/').pop();
    writes.push(`${method} ${id}`);
    const at = rows.findIndex((row) => row.serverId === id);
    if (method === 'DELETE') {
      rows.splice(at, 1);
      return {};
    }
    const next = { ...(body as PublicBookmark), revision: `r${writes.length}` };
    if (at < 0) rows.push(next);
    else rows[at] = next;
    return { revision: next.revision };
  };
  return { call, writes, rows };
}

test('a first sync uploads names and addresses only, and keeps trust here', async () => {
  const local = { ...home, pin: 'AA:BB', startup: true as const };
  const sent: object[] = [];
  const result = await reconcile([local], [], async (_path, body) => {
    if (!body) return { bookmarks: [] };
    sent.push(body);
    return { revision: 'r1' };
  });
  assert.deepEqual(sent, [{ ...home, revision: 0 }]);
  assert.equal(result[0].pin, 'AA:BB');
  assert.equal(result[0].revision, 'r1');
});

test('a server saved on another device arrives without trust', async () => {
  const { call, writes } = site([{ ...work, revision: 'w1' }]);
  const result = await reconcile([{ ...home, pin: 'AA' }], [], call);
  assert.deepEqual(writes, ['PUT home-server-id-0001']);
  const arrived = result.find((item) => item.serverId === work.serverId) as Record<string, unknown>;
  assert.equal(arrived.host, 'work.example');
  assert.equal(arrived.pin, undefined);
});

test('a removal here is removed from the account, and one made elsewhere is removed here', async () => {
  const base = [{ ...home, revision: 'h1' }, { ...work, revision: 'w1' }];
  const there = site(base.map((row) => ({ ...row })));
  assert.deepEqual((await reconcile([base[1]], base, there.call)).map((item) => item.serverId), [work.serverId]);
  assert.deepEqual(there.writes, ['DELETE home-server-id-0001']);
  // Gone from the site, unchanged here: it goes here too, and is not uploaded again.
  const gone = site([{ ...work, revision: 'w1' }]);
  assert.deepEqual((await reconcile(base, base, gone.call)).map((item) => item.serverId), [work.serverId]);
  assert.deepEqual(gone.writes, []);
});

test('a rebuilt server replaces its old entry: the old id is deleted before the new one is saved', async () => {
  const base = [{ ...home, revision: 'h1' }];
  const there = site([{ ...home, revision: 'h1' }]);
  const rebuilt = { ...home, serverId: 'home-server-id-0002' };
  const result = await reconcile([rebuilt], base, there.call);
  assert.deepEqual(there.writes, ['DELETE home-server-id-0001', 'PUT home-server-id-0002']);
  assert.deepEqual(result.map((item) => item.serverId), ['home-server-id-0002']);
});

test('a rename elsewhere is taken; a change on both sides is a conflict and writes nothing', async () => {
  const base = [{ ...home, revision: 'h1' }];
  const renamed = site([{ ...home, name: 'House', revision: 'h2' }]);
  assert.equal((await reconcile(base, base, renamed.call))[0].name, 'House');
  const both = site([{ ...home, name: 'House', revision: 'h2' }]);
  await assert.rejects(reconcile([{ ...home, name: 'Den' }], base, both.call), /Bookmark conflict/);
  assert.deepEqual(both.writes, []);
  // A new address on the site is never given this computer's trusted certificate.
  const moved = site([{ ...home, host: 'other.example', revision: 'h2' }]);
  await assert.rejects(reconcile([{ ...home, pin: 'AA' }], base, moved.call), /Bookmark conflict/);
});

test('more than twenty servers, or two at one address, are left for the person', async () => {
  const many = Array.from({ length: 20 }, (_, n) => ({ serverId: `server-id-number-${n + 10}`, name: `S${n}`, host: `s${n}.example`, port: 9987, revision: 'r' }));
  await assert.rejects(reconcile(many, many, site([...many, { ...work, revision: 'w1' }]).call), /Bookmark conflict/);
  const clash = site([{ ...work, host: home.host, port: home.port, revision: 'w1' }]);
  await assert.rejects(reconcile([home], [], clash.call), /Bookmark conflict/);
});

test('a site without bookmark sync leaves the list alone', async () => {
  await assert.rejects(reconcile([home], [], async () => ({})), /unavailable/);
});
