// Draws braidd's commit-graph rows. The daemon lays lanes out once; each
// row here only turns its lines into SVG paths, so rows draw on their own
// and the list can scroll virtually.

import type { GraphRow, LogCommit } from './types.ts';

/** Pixels per lane. */
export const LANE = 14;
export const NODE_R = 4;

/** Eight lane colours, all tokens. Authorship and status colours are kept
 * for what they mean; lanes use the lens hue and the inks. */
export const LANE_COLOURS = [
  'var(--lens-5)',
  'var(--ink-muted)',
  'var(--lens-3)',
  'var(--line-strong)',
  'var(--lens-4)',
  'var(--ink-faint)',
  'var(--lens-2)',
  'var(--ink)',
] as const;

export function laneColour(i: number): string {
  const n = LANE_COLOURS.length;
  return LANE_COLOURS[((i % n) + n) % n] ?? 'var(--ink-muted)';
}

/** The centre of a lane. */
export function laneX(lane: number): number {
  return LANE / 2 + lane * LANE;
}

/** The graph column's width for `width` lanes. */
export function graphWidth(width: number): number {
  return Math.max(1, width) * LANE;
}

export interface Stroke {
  d: string;
  colour: string;
}

const r = (n: number): number => Math.round(n * 100) / 100;

/** The row's lines as SVG paths, for a row `h` pixels tall. */
export function rowPaths(row: GraphRow, h: number): Stroke[] {
  const mid = h / 2;
  const xn = laneX(row.lane);
  const out: Stroke[] = [];
  for (const [kind, from, to, colour] of row.lines) {
    let d: string;
    if (kind === 0) {
      const x = laneX(from);
      d = `M ${x} 0 V ${h}`;
    } else if (kind === 1) {
      const x = laneX(from);
      d = x === xn ? `M ${x} 0 V ${mid}` : `M ${x} 0 C ${x} ${r(h * 0.35)} ${xn} ${r(h * 0.15)} ${xn} ${mid}`;
    } else {
      const x = laneX(to);
      d = x === xn ? `M ${xn} ${mid} V ${h}` : `M ${xn} ${mid} C ${xn} ${r(h * 0.85)} ${x} ${r(h * 0.65)} ${x} ${h}`;
    }
    out.push({ d, colour: laneColour(colour) });
  }
  return out;
}

export type NodeShape = 'commit' | 'merge' | 'head' | 'stash';

export function nodeShape(c: LogCommit, head: string | null): NodeShape {
  if (c.refs.some((l) => l.kind === 'stash')) return 'stash';
  if (head && c.sha === head) return 'head';
  if (c.parents.length > 1) return 'merge';
  return 'commit';
}

/** What a screen reader hears for a row's place in the graph. */
export function graphLabel(c: LogCommit): string {
  if (c.parents.length > 1) return `merge of ${c.parents.length} parents`;
  if (c.parents.length === 0) return 'first commit';
  return '';
}

/** Every loaded commit reachable from `from` by parents. */
function reach(byId: Map<string, LogCommit>, from: string | null): Set<string> {
  const out = new Set<string>();
  if (!from) return out;
  const stack = [from];
  while (stack.length) {
    const sha = stack.pop() as string;
    if (out.has(sha)) continue;
    const c = byId.get(sha);
    if (!c) continue;
    out.add(sha);
    for (const p of c.parents) stack.push(p);
  }
  return out;
}

/** Commits to push (on HEAD, not upstream) and to pull (on upstream, not
 * HEAD), among those loaded. */
export function pushPull(
  commits: LogCommit[],
  head: string | null,
  upstream: string | null,
): { push: Set<string>; pull: Set<string> } {
  if (!head || !upstream || head === upstream) return { push: new Set(), pull: new Set() };
  const byId = new Map(commits.map((c) => [c.sha, c]));
  const mine = reach(byId, head);
  const theirs = reach(byId, upstream);
  const push = new Set([...mine].filter((s) => !theirs.has(s)));
  const pull = new Set([...theirs].filter((s) => !mine.has(s)));
  return { push, pull };
}
