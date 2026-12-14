// Three-way comparison against the last successfully observed remote state.
// Device-only fields never cross the API. Offline removals are inferred from base.
export type PublicBookmark = {
  serverId: string;
  name: string;
  host: string;
  port: number;
  revision?: string;
};
type Call = (
  path: string,
  body?: object,
  method?: "GET" | "PUT" | "DELETE",
) => Promise<{ bookmarks?: PublicBookmark[]; revision?: string }>;
function same(a: PublicBookmark, b: PublicBookmark) {
  return a.host === b.host && a.port === b.port && a.name === b.name;
}
export async function reconcile<T extends PublicBookmark>(
  local: T[],
  base: PublicBookmark[],
  call: Call,
) {
  const path = "/voice/bookmarks";
  const remote = (await call(path)).bookmarks;
  if (!Array.isArray(remote)) throw Error("Bookmark sync unavailable");
  const result: T[] = [];
  const previous = new Map(base.map((x) => [x.serverId, x]));
  const current = new Map(local.map((x) => [x.serverId, x]));
  const cloud = new Map(remote.map((x) => [x.serverId, x]));
  const conflict = () => {
    throw Error("Bookmark conflict. Review the saved server on both devices.");
  };
  for (const old of base) {
    if (!current.has(old.serverId) && cloud.has(old.serverId)) {
      if (cloud.get(old.serverId)?.revision !== old.revision) conflict();
      await call(
        path + "/" + old.serverId,
        { revision: old.revision },
        "DELETE",
      );
      cloud.delete(old.serverId);
    }
  }
  for (const item of local) {
    const { serverId, name, host, port } = item;
    const prior = previous.get(serverId),
      other = cloud.get(serverId);
    if (prior && !other) {
      if (!same(item, prior)) conflict();
      continue;
    }
    if (other && same(item, other)) {
      result.push({ ...item, revision: other.revision });
      continue;
    }
    if (
      other &&
      (!prior || !same(item, prior)) &&
      other.revision !== prior?.revision
    )
      conflict();
    if (other && prior && same(item, prior)) {
      if (item.host !== other.host || item.port !== other.port) conflict();
      result.push({ ...item, name: other.name, revision: other.revision });
      continue;
    }
    const { revision } = await call(
      path + "/" + serverId,
      { serverId, name, host, port, revision: prior?.revision ?? 0 },
      "PUT",
    );
    if (!revision) conflict();
    result.push({ ...item, revision });
  }
  for (const { serverId, name, host, port, revision } of cloud.values()) {
    if (current.has(serverId)) continue;
    if (
      result.some((x) => x.host === host && x.port === port) ||
      result.length >= 20
    )
      conflict();
    result.push({ serverId, name, host, port, revision } as T);
  }
  return result;
}
