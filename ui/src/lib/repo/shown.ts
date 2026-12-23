// Which refs the graph shows, remembered per repo: every ref but the
// hidden ones, the current branch, or only the picked ones. Refs go by
// their full names, so a branch and a tag of the same name stay apart.

import type { Refs } from './types.ts';

export interface Shown {
  scope: 'all' | 'head' | 'refs';
  /** With scope `refs`: the picked ones. */
  refs: string[];
  /** With scope `all`: the hidden ones; `refs/remotes/x/*` is a whole
   * remote. Kept while another scope is chosen. */
  hide: string[];
}

export interface KnownRef {
  full: string;
  name: string;
  kind: 'branch' | 'remote' | 'tag' | 'stash';
  current: boolean;
}

export const localRef = (name: string): string => `refs/heads/${name}`;
export const remoteRef = (full: string): string => `refs/remotes/${full}`;
export const tagRef = (name: string): string => `refs/tags/${name}`;
export const wholeRemote = (remote: string): string => `refs/remotes/${remote}/*`;

/** Every stash, as one thing to show or hide. */
export const STASHES = 'refs/stash';

export const shownKey = (repo: string): string => `braid.shown.${repo}`;

export function parseShown(raw: string | null): Shown {
  const names = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string' && /^refs\/\S+$/.test(x)) : []);
  try {
    const v = JSON.parse(raw ?? '') as Partial<Shown>;
    const refs = names(v.refs);
    const scope = v.scope === 'head' ? 'head' : v.scope === 'refs' && refs.length ? 'refs' : 'all';
    return { scope, refs: scope === 'refs' ? refs : [], hide: names(v.hide) };
  } catch {
    return { scope: 'all', refs: [], hide: [] };
  }
}

/** Every branch, remote branch and tag, and the stashes if there are any. */
export function knownRefs(refs: Refs): KnownRef[] {
  return [
    ...refs.branches.map((b) => ({ full: localRef(b.name), name: b.name, kind: 'branch' as const, current: b.current })),
    ...refs.remotes.flatMap((r) => r.branches.map((b) => ({ full: remoteRef(b.full), name: b.full, kind: 'remote' as const, current: false }))),
    ...refs.tags.map((t) => ({ full: tagRef(t.name), name: t.name, kind: 'tag' as const, current: false })),
    ...(refs.stashes.length ? [{ full: STASHES, name: 'Stashes', kind: 'stash' as const, current: false }] : []),
  ];
}

/** `origin/main`, `v1`, `stashes`, or `everything on origin`. */
export function refName(full: string): string {
  if (full === STASHES) return 'stashes';
  const name = full.replace(/^refs\/(heads|remotes|tags)\//, '');
  return name.endsWith('/*') ? `everything on ${name.slice(0, -2)}` : name;
}

const covers = (pattern: string, ref: string): boolean =>
  pattern === ref || (pattern.endsWith('/*') && ref.startsWith(pattern.slice(0, -1)));

/** Whether the graph is asked to show `ref` itself. (Its commits may be
 * listed anyway, through another ref.) */
export function isShown(s: Shown, ref: string): boolean {
  if (s.scope === 'all') return !s.hide.some((h) => covers(h, ref));
  return s.scope === 'refs' && s.refs.includes(ref);
}

/** Shows or hides one ref, or a whole remote. */
export function setShown(s: Shown, ref: string, on: boolean, known: KnownRef[]): Shown {
  const under = known.map((k) => k.full).filter((k) => covers(ref, k));
  if (s.scope !== 'all') {
    // "Only the current branch" is a pick of one: others join it.
    const picked = s.scope === 'head' ? known.filter((k) => k.current).map((k) => k.full) : s.refs;
    const rest = picked.filter((r) => !covers(ref, r));
    const refs = on ? [...rest, ...(ref.endsWith('/*') ? under : [ref])] : rest;
    if (s.scope === 'head' && !on) return s;
    return refs.length ? { ...s, scope: 'refs', refs } : { ...s, scope: 'head', refs: [] };
  }
  if (!on) return { ...s, hide: [...s.hide.filter((h) => !covers(ref, h)), ref] };
  // One branch of a hidden remote comes back: the others stay hidden by name.
  const hide = s.hide.flatMap((h) =>
    covers(ref, h) ? [] : covers(h, ref) ? known.map((k) => k.full).filter((k) => covers(h, k) && k !== ref) : [h],
  );
  return { ...s, hide };
}

/** The same choice without refs that are gone. */
export function pruneShown(s: Shown, refs: Refs): Shown {
  const known = new Set(knownRefs(refs).map((k) => k.full));
  for (const r of refs.remotes) known.add(wholeRemote(r.name));
  // Hidden stashes stay hidden while there are none.
  known.add(STASHES);
  const keep = (list: string[]): string[] => (list.every((r) => known.has(r)) ? list : list.filter((r) => known.has(r)));
  const next = { ...s, refs: keep(s.refs), hide: keep(s.hide) };
  if (next.refs === s.refs && next.hide === s.hide) return s;
  return next.scope === 'refs' && !next.refs.length ? { ...next, scope: 'all' } : next;
}

/** What the graph shows, for the button that changes it. */
export function shownLabel(s: Shown): string {
  if (s.scope === 'head') return 'Current branch';
  if (s.scope === 'refs') return s.refs.length === 1 ? refName(s.refs[0] ?? '') : `${s.refs.length} branches`;
  return s.hide.length ? `All but ${s.hide.length}` : 'All branches';
}
