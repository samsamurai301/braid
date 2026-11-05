// Finds the deepest drawn region under a world point by walking the
// containment tree: no GPU picking pass needed (ADR-006).

import type { Graph } from '../graph.ts';
import type { MapNode } from '../types.ts';

/** Regions smaller than this on screen can't be picked. */
const MIN_PICK_PX = 3;

export function pick(graph: Graph, wx: number, wy: number, scale: number): MapNode | null {
  let cur = graph.get(graph.root);
  let found: MapNode | null = null;
  while (cur) {
    let next: MapNode | undefined;
    for (const id of graph.children.get(cur.id) ?? []) {
      const n = graph.nodes.get(id);
      if (!n) continue;
      const [x, y, w, h] = n.rect;
      if (wx >= x && wx < x + w && wy >= y && wy < y + h && Math.min(w, h) * scale >= MIN_PICK_PX) {
        next = n;
        break;
      }
    }
    if (!next) break;
    if (!(next.kind === 'group' && graph.groupHidden())) found = next;
    cur = next;
  }
  return found;
}
