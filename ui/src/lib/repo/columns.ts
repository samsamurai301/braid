// The commit list's columns: widths the person set, columns they hid, and
// what fits. The subject takes what the others leave and is always there.

export type ColumnId = 'graph' | 'author' | 'date' | 'sha';

export interface Columns {
  /** Set by hand; the others keep their usual width. */
  widths: Partial<Record<ColumnId, number>>;
  hidden: ColumnId[];
}

export interface Column {
  id: ColumnId;
  label: string;
  /** Its usual width in pixels; the graph's follows its lanes. */
  usual: number;
  min: number;
  max: number;
}

export const COLUMNS: Column[] = [
  { id: 'graph', label: 'Graph', usual: 24, min: 24, max: 480 },
  { id: 'author', label: 'Author', usual: 150, min: 56, max: 400 },
  { id: 'date', label: 'Date', usual: 104, min: 64, max: 260 },
  { id: 'sha', label: 'SHA', usual: 72, min: 64, max: 360 },
];

/** The subject never gets narrower than this while a column can go. */
const SUBJECT_MIN = 260;
/** Between two columns, and the row's own sides. */
const GAP = 8;
const SIDES = 20;
/** Dropped in this order when they don't fit. */
const GIVE_WAY: ColumnId[] = ['sha', 'author', 'date'];

export const COLUMNS_KEY = 'braid.columns';
export const NO_COLUMNS: Columns = { widths: {}, hidden: [] };

const column = (id: ColumnId): Column => COLUMNS.find((c) => c.id === id) as Column;

export function clampWidth(id: ColumnId, width: number): number {
  const c = column(id);
  return Math.round(Math.min(c.max, Math.max(c.min, width)));
}

export function parseColumns(raw: string | null): Columns {
  try {
    const v = JSON.parse(raw ?? '') as { widths?: Record<string, unknown>; hidden?: unknown };
    const widths: Columns['widths'] = {};
    for (const { id } of COLUMNS) {
      const w = v.widths?.[id];
      if (typeof w === 'number' && Number.isFinite(w)) widths[id] = clampWidth(id, w);
    }
    const hidden = Array.isArray(v.hidden) ? v.hidden : [];
    return { widths, hidden: COLUMNS.map((c) => c.id).filter((id) => hidden.includes(id)) };
  } catch {
    return NO_COLUMNS;
  }
}

/** The width of a shown column. */
export function widthOf(c: Columns, id: ColumnId, graph: number): number {
  return c.widths[id] ?? (id === 'graph' ? graph : column(id).usual);
}

export function resize(c: Columns, id: ColumnId, width: number): Columns {
  return { ...c, widths: { ...c.widths, [id]: clampWidth(id, width) } };
}

/** Back to the column's usual width. */
export function resetWidth(c: Columns, id: ColumnId): Columns {
  const { [id]: _, ...widths } = c.widths;
  return { ...c, widths };
}

export function toggleColumn(c: Columns, id: ColumnId): Columns {
  const hidden = c.hidden.includes(id) ? c.hidden.filter((h) => h !== id) : [...c.hidden, id];
  return { ...c, hidden };
}

/** The columns drawn in a list `width` wide, and the grid that places
 * them. `graph` is the width its lanes ask for. */
export function fit(c: Columns, graph: number, width: number): { shown: ColumnId[]; template: string } {
  let shown = COLUMNS.map((x) => x.id).filter((id) => !c.hidden.includes(id));
  const subject = (): number => width - SIDES - shown.reduce((sum, id) => sum + widthOf(c, id, graph) + GAP, 0);
  for (const id of GIVE_WAY) if (subject() < SUBJECT_MIN) shown = shown.filter((x) => x !== id);
  const px = (id: ColumnId): string => `${widthOf(c, id, graph)}px`;
  const parts = [...(shown.includes('graph') ? [px('graph')] : []), 'minmax(0, 1fr)', ...shown.filter((id) => id !== 'graph').map(px)];
  return { shown, template: parts.join(' ') };
}

/** A width after an arrow key on the column's divider: the divider moves
 * the way the arrow points. Null when the key isn't one of its keys. */
export function widthKey(id: ColumnId, width: number, key: string, big: boolean): number | null {
  const step = big ? 40 : 8;
  // The graph's divider is on its right, the others' on their left.
  const out = id === 'graph' ? 'ArrowRight' : 'ArrowLeft';
  const back = id === 'graph' ? 'ArrowLeft' : 'ArrowRight';
  const c = column(id);
  if (key === out) return clampWidth(id, width + step);
  if (key === back) return clampWidth(id, width - step);
  if (key === 'Home') return c.min;
  if (key === 'End') return c.max;
  return null;
}

export const SPLIT_KEY = 'braid.history-split';
export const SPLIT = { usual: 0.45, min: 0.2, max: 0.8 };

export function clampSplit(v: number): number {
  return Number.isFinite(v) ? Math.min(SPLIT.max, Math.max(SPLIT.min, v)) : SPLIT.usual;
}

/** The commit list's share of the height, as remembered. */
export function parseSplit(raw: string | null): number {
  return raw === null || raw === '' ? SPLIT.usual : clampSplit(Number(raw));
}
