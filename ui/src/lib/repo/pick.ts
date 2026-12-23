// Picking several rows of the sidebar, to act on them together: branches,
// remote branches, tags or stashes, one kind at a time.

import type { NodeKind, TreeNode } from './tree.ts';

const KINDS: NodeKind[] = ['branch', 'remote-branch', 'tag', 'stash'];

export const pickable = (n: TreeNode | undefined): n is TreeNode => !!n && KINDS.includes(n.kind);

/** The picked rows that are there to see, in the sidebar's order: one in a
 * folded folder, or filtered out, isn't acted on unseen. */
export function pickedRows(rows: TreeNode[], picks: string[]): TreeNode[] {
  return rows.filter((r) => picks.includes(r.id));
}

/** One row more or less. The first pick takes the row that was active with
 * it; a row of another kind starts over. */
export function togglePick(rows: TreeNode[], picks: string[], active: string, id: string): string[] {
  const n = rows.find((r) => r.id === id);
  if (!pickable(n)) return picks;
  const now = pickedRows(rows, picks);
  const start = now.length ? now : rows.filter((r) => r.id === active && r.id !== id);
  const same = start.filter((r) => r.kind === n.kind).map((r) => r.id);
  return same.includes(id) ? same.filter((x) => x !== id) : [...same, id];
}

/** Every row of the anchor's kind from the anchor to `to`, both included. */
export function rangePick(rows: TreeNode[], anchor: string, to: string): string[] {
  const [a, b] = [rows.findIndex((r) => r.id === anchor), rows.findIndex((r) => r.id === to)];
  const from = rows[a];
  if (!pickable(from) || b < 0) return [];
  return rows
    .slice(Math.min(a, b), Math.max(a, b) + 1)
    .filter((r) => r.kind === from.kind)
    .map((r) => r.id);
}

/** Every row of the same kind, under the same remote for remote branches. */
export function pickAll(rows: TreeNode[], id: string): string[] {
  const n = rows.find((r) => r.id === id);
  if (!pickable(n)) return [];
  const remote = (r: TreeNode): string => (r.data.kind === 'remote-branch' ? r.data.branch.remote : '');
  return rows.filter((r) => r.kind === n.kind && remote(r) === remote(n)).map((r) => r.id);
}

const WORDS: Partial<Record<NodeKind, [string, string]>> = {
  branch: ['branch', 'branches'],
  'remote-branch': ['remote branch', 'remote branches'],
  tag: ['tag', 'tags'],
  stash: ['stash', 'stashes'],
};

/** `3 branches picked`. */
export function pickedWords(rows: TreeNode[]): string {
  const [one, many] = WORDS[rows[0]?.kind ?? 'branch'] ?? ['row', 'rows'];
  return `${rows.length} ${rows.length === 1 ? one : many} picked`;
}
