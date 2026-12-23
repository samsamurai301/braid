// Picking several rows of a list with shift and ⌘ (or Ctrl), as lists on
// every system do it.

export interface Keys {
  shiftKey?: boolean;
  metaKey?: boolean;
  ctrlKey?: boolean;
}

/** The rows picked after a click on `id`, and where the next shift click
 * starts from. */
export function pick(list: string[], had: ReadonlySet<string>, anchor: string | null, id: string, keys: Keys = {}): { set: Set<string>; anchor: string } {
  const toggle = !!keys.metaKey || !!keys.ctrlKey;
  const set = new Set(toggle ? had : []);
  const from = anchor === null ? -1 : list.indexOf(anchor);
  const to = list.indexOf(id);
  if (keys.shiftKey && from >= 0 && to >= 0) {
    for (const x of list.slice(Math.min(from, to), Math.max(from, to) + 1)) set.add(x);
    return { set, anchor: list[from] ?? id };
  }
  if (toggle && set.has(id)) set.delete(id);
  else set.add(id);
  return { set, anchor: id };
}

/** What a menu opened on `id` is about: every picked row when it's one of
 * them, else that row alone. */
export function menuFor(list: string[], picked: ReadonlySet<string>, id: string): string[] {
  return picked.has(id) ? list.filter((x) => picked.has(x)) : [id];
}
