// A commit, a branch or a comparison on the map: the Changes lens with its
// lines instead of the last 24 hours'. Only the colours change; braidd says
// how many lines fall in each region, and the layout stays as it is.

import { api } from '../api.ts';
import type { MapNode } from '../types.ts';
import { changeStep } from './lens.ts';

/** What to show: the words `diff` takes, or a branch since it forked. */
export interface MapRequest {
  ws: string;
  repo: string;
  wt: string | null;
  of: { from: 'work' | 'index' | 'commit' | 'range' | 'tree' | 'stash' | 'stash-work' | 'branch'; sha?: string; base?: string; index?: number; parent?: number };
  /** "commit abc1234", "feat/login", "v1.0 → main". */
  name: string;
  /** Its subject, or what is compared. */
  detail: string;
}

/** `GET map`. */
export interface OnMap {
  /** `[node, lines changed, files changed]`, containers summed. */
  nodes: [string, number, number][];
  lines: number;
  files: number;
  gone: string[];
  gone_count: number;
  against: string | null;
}

export interface Changed {
  lines: number;
  files: number;
}

export interface Mapped extends Omit<OnMap, 'nodes'> {
  request: MapRequest;
  counts: ReadonlyMap<string, Changed>;
}

export async function loadMapped(request: MapRequest): Promise<Mapped> {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries({ ...request.of, wt: request.wt })) if (v !== undefined && v !== null) q.set(k, String(v));
  const { nodes, ...rest } = await api<OnMap>(`/v1/repos/${encodeURIComponent(request.ws)}/${encodeURIComponent(request.repo)}/map?${q}`);
  return { ...rest, request, counts: new Map(nodes.map(([id, lines, files]) => [id, { lines, files }])) };
}

/** Whether it follows files on disk, and has to be read again. */
export const live = (m: Mapped): boolean => ['work', 'index', 'tree'].includes(m.request.of.from);

/** What the Changes lens counts in a node: of what is shown, else of the
 * last 24 hours. */
export function changedIn(n: MapNode, shown: Mapped | null): Changed {
  if (!shown) return { lines: n.changes, files: n.changes ? 1 : 0 };
  return shown.counts.get(n.id) ?? { lines: 0, files: 0 };
}

/** The lens step; a changed file without lines (an image, a rename) still
 * shows, at the lowest. */
export const stepOf = (c: Changed): ReturnType<typeof changeStep> => changeStep(Math.max(c.lines, c.files ? 1 : 0));
