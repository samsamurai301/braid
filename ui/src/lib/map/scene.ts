// Turns the loaded graph into renderer instances, parents before children.

import type { Graph } from '../graph.ts';
import type { MapNode } from '../types.ts';
import { heatStep } from '../observe.ts';
import { authorship, type LensId } from './lens.ts';
import { changedIn, stepOf, type Mapped } from './mapped.ts';
import type { Palette, RGBA } from './palette.ts';
import { Outline, Pattern, Ring, STRIDE } from './renderer.ts';

export interface SceneInput {
  graph: Graph;
  palette: Palette;
  lens: LensId;
  selected: string | null;
  hovered: string | null;
  /** What the Changes lens shows instead of the last 24 hours. */
  mapped?: Mapped | null;
  /** When an agent last wrote in a node, for the Agents lens. */
  heat?: ReadonlyMap<string, { at: number }>;
  now?: number;
  /** Regions two agents, or two checkouts, are changing at once. */
  overlaps?: ReadonlyMap<string, 'warn' | 'crit'>;
  /** World point instances are stored relative to, for float precision. */
  origin: [number, number];
}

export interface Scene {
  data: Float32Array;
  count: number;
}

export interface Style {
  fill: RGBA;
  pattern: number;
}

/** The fill and pattern a node gets under the active lens. `mapped` is what
 * the Changes lens shows, `heat` the node's step on the Agents lens. */
export function styleOf(
  n: MapNode,
  depth: number,
  hasLoadedKids: boolean,
  lens: LensId,
  p: Palette,
  { mapped = null, heat = 0 }: { mapped?: Mapped | null; heat?: number } = {},
): Style {
  const base = depth % 2 === 1 ? p.regionA : p.regionB;
  // A lens paints leaves and collapsed containers; open containers keep
  // their paper so the nesting stays readable.
  const painted = n.kind === 'file' || !hasLoadedKids;
  if (painted && lens === 'changes') {
    const step = stepOf(changedIn(n, mapped));
    if (step > 0) return { fill: p.lens[step - 1] ?? base, pattern: Pattern.solid };
  }
  if (painted && lens === 'agents' && heat > 0) return { fill: p.lens[heat - 1] ?? base, pattern: Pattern.solid };
  if (painted && lens === 'ai') {
    // Authorship is colour plus pattern: human solid, AI hatched, mixed
    // dotted, unknown hollow.
    switch (authorship(n)) {
      case 'ai':
        return { fill: p.ai, pattern: Pattern.hatch };
      case 'mixed':
        return { fill: p.mixed, pattern: Pattern.dots };
      case 'human':
        return { fill: p.human, pattern: Pattern.solid };
      case 'unknown':
        return { fill: p.unknown, pattern: Pattern.hollow };
    }
  }
  return { fill: base, pattern: Pattern.solid };
}


export function buildScene(input: SceneInput, reuse?: Float32Array): Scene {
  const { graph, palette, lens, selected, hovered, origin, mapped, heat, now = Date.now(), overlaps } = input;
  const size = (graph.nodes.size + 3 + (overlaps?.size ?? 0)) * STRIDE;
  const data = reuse && reuse.length >= size ? reuse : new Float32Array(Math.max(size, 1024));
  let count = 0;
  const root = graph.get(graph.root);
  if (!root) return { data, count };
  const hiddenGroup = graph.groupHidden();

  // The workspace itself: the sunken ground the regions sit on.
  {
    const o = 0;
    data[o] = root.rect[0] - origin[0];
    data[o + 1] = root.rect[1] - origin[1];
    data[o + 2] = root.rect[2];
    data[o + 3] = root.rect[3];
    data.set(palette.sunken, o + 4);
    data[o + 8] = Pattern.solid;
    data[o + 9] = Outline.none;
    data[o + 10] = Ring.none;
    data[o + 11] = 0;
    count = 1;
  }

  const stack: [string, number][] = [];
  for (const id of graph.children.get(root.id) ?? []) stack.push([id, 1]);
  while (stack.length) {
    const [id, depth] = stack.pop() as [string, number];
    const n = graph.nodes.get(id);
    if (!n) continue;
    const kids = graph.children.get(id);
    const skip = n.kind === 'group' && hiddenGroup;
    const childDepth = skip ? depth : depth + 1;
    if (!skip) {
      const touched = lens === 'agents' ? heat?.get(id) : undefined;
      const step = touched ? heatStep(touched.at, now) : 0;
      const { fill, pattern } = styleOf(n, depth, !!kids && kids.size > 0, lens, palette, { mapped, heat: step });
      const o = count * STRIDE;
      data[o] = n.rect[0] - origin[0];
      data[o + 1] = n.rect[1] - origin[1];
      data[o + 2] = n.rect[2];
      data[o + 3] = n.rect[3];
      data[o + 4] = fill[0];
      data[o + 5] = fill[1];
      data[o + 6] = fill[2];
      data[o + 7] = fill[3];
      data[o + 8] = pattern;
      data[o + 9] = n.kind === 'file' ? Outline.line : Outline.strong;
      data[o + 10] = Ring.none;
      data[o + 11] = 0;
      count++;
    }
    if (kids) for (const k of kids) stack.push([k, childDepth]);
  }
  // Rings go on top, so a selected folder's children can't hide them.
  const ring = (id: string | null, kind: number) => {
    const n = graph.get(id);
    if (!n || n.kind === 'workspace' || (n.kind === 'group' && hiddenGroup)) return;
    const o = count * STRIDE;
    data[o] = n.rect[0] - origin[0];
    data[o + 1] = n.rect[1] - origin[1];
    data[o + 2] = n.rect[2];
    data[o + 3] = n.rect[3];
    data.fill(0, o + 4, o + 8);
    data[o + 8] = Pattern.solid;
    data[o + 9] = Outline.none;
    data[o + 10] = kind;
    data[o + 11] = 0;
    count++;
  };
  for (const [id, kind] of overlaps ?? []) ring(id, kind === 'crit' ? Ring.crit : Ring.warn);
  if (hovered !== selected) ring(hovered, Ring.hover);
  ring(selected, Ring.selected);
  return { data, count };
}
