// Collapsed merges in the graph (Fork: collapse merges, collapse all):
// which merges hide the commits their side brought in, remembered per repo,
// and how many commits a merge would hide.

export interface Collapse {
  /** Every merge collapsed. */
  all: boolean;
  /** Otherwise these merges, newest choice last. */
  shas: string[];
}

export const NO_COLLAPSE: Collapse = { all: false, shas: [] };

/** At most this many merges are remembered; the oldest choices go first. */
export const COLLAPSE_MAX = 300;

/** Where a repo's choice is kept in localStorage. */
export function collapseKey(repo: string): string {
  return `braid.collapse.${repo}`;
}

export function parseCollapse(raw: string | null): Collapse {
  if (!raw) return NO_COLLAPSE;
  try {
    const v = JSON.parse(raw) as Partial<Collapse>;
    const shas = Array.isArray(v.shas) ? v.shas.filter((s): s is string => typeof s === 'string' && /^[0-9a-f]{7,64}$/.test(s)) : [];
    return { all: v.all === true, shas: shas.slice(-COLLAPSE_MAX) };
  } catch {
    return NO_COLLAPSE;
  }
}

/** The log request's `collapse`: `all`, the SHAs, or nothing. */
export function collapseParam(c: Collapse): string | null {
  if (c.all) return 'all';
  return c.shas.length ? c.shas.join(',') : null;
}

export function isCollapsed(c: Collapse, sha: string): boolean {
  return c.all || c.shas.includes(sha);
}

/** Collapses or expands one merge. With every merge collapsed, expanding
 * one turns "all" into the list of the other merges in view. */
export function toggleCollapse(c: Collapse, sha: string, mergesInView: string[]): Collapse {
  if (c.all) return { all: false, shas: mergesInView.filter((m) => m !== sha).slice(-COLLAPSE_MAX) };
  if (c.shas.includes(sha)) return { all: false, shas: c.shas.filter((s) => s !== sha) };
  return { all: false, shas: [...c.shas, sha].slice(-COLLAPSE_MAX) };
}

interface Node {
  sha: string;
  parents: string[];
}

/** How many commits in `commits` only `merge`'s second and later parents
 * reach: what collapsing it would hide. Commits outside the list don't
 * count, as braidd only hides what it returned. */
export function sideCount(commits: Node[], merge: string, byId?: Map<string, Node>): number {
  const index = byId ?? new Map(commits.map((c) => [c.sha, c]));
  const m = index.get(merge);
  if (!m || m.parents.length < 2) return 0;
  const walk = (from: string[], stop: Set<string>): Set<string> => {
    const seen = new Set<string>();
    const todo = from.filter((p) => index.has(p) && !stop.has(p));
    while (todo.length) {
      const s = todo.pop() as string;
      if (seen.has(s) || stop.has(s)) continue;
      seen.add(s);
      for (const p of index.get(s)?.parents ?? []) if (index.has(p) && !seen.has(p) && !stop.has(p)) todo.push(p);
    }
    return seen;
  };
  const mainline = walk([m.parents[0] as string], new Set());
  return walk(m.parents.slice(1), mainline).size;
}
