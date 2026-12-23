// Diff helpers: changed words within paired lines, side-by-side rows, line
// selections for staging, finding text and counting changes.

import type { DiffFile, DiffLine, Hunk, Whitespace } from './types.ts';

export interface Span {
  text: string;
  changed: boolean;
}

const TOKEN = /\w+|\s+|[^\w\s]/gu;
/** Above this many tokens per side, a line is marked whole: cheap and clear. */
const MAX_TOKENS = 400;

function tokens(s: string): string[] {
  return s.match(TOKEN) ?? [];
}

function merge(spans: Span[]): Span[] {
  const out: Span[] = [];
  for (const s of spans) {
    const last = out[out.length - 1];
    if (last && last.changed === s.changed) last.text += s.text;
    else if (s.text) out.push({ ...s });
  }
  return out;
}

/** Which words changed between a removed line `a` and its added partner
 * `b`: the longest common run of tokens stays plain, the rest is marked. */
export function wordDiff(a: string, b: string): { a: Span[]; b: Span[] } {
  const ta = tokens(a);
  const tb = tokens(b);
  if (ta.length > MAX_TOKENS || tb.length > MAX_TOKENS) {
    return { a: [{ text: a, changed: true }], b: [{ text: b, changed: true }] };
  }
  const n = ta.length;
  const m = tb.length;
  // LCS table, from the end.
  const dp: number[][] = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) {
    const row = dp[i] as number[];
    const below = dp[i + 1] as number[];
    for (let j = m - 1; j >= 0; j--) {
      row[j] = ta[i] === tb[j] ? (below[j + 1] ?? 0) + 1 : Math.max(below[j] ?? 0, row[j + 1] ?? 0);
    }
  }
  const sa: Span[] = [];
  const sb: Span[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (ta[i] === tb[j]) {
      sa.push({ text: ta[i] ?? '', changed: false });
      sb.push({ text: tb[j] ?? '', changed: false });
      i++;
      j++;
    } else if ((dp[i + 1]?.[j] ?? 0) >= (dp[i]?.[j + 1] ?? 0)) {
      sa.push({ text: ta[i++] ?? '', changed: true });
    } else {
      sb.push({ text: tb[j++] ?? '', changed: true });
    }
  }
  while (i < n) sa.push({ text: ta[i++] ?? '', changed: true });
  while (j < m) sb.push({ text: tb[j++] ?? '', changed: true });
  // Changed whitespace alone between unchanged words reads as noise.
  return { a: merge(sa), b: merge(sb) };
}

/** Removed and added lines that face each other: in each run of `-` lines
 * followed by a run of `+` lines, the i-th of each. Maps line index to its
 * partner's index, both ways. */
export function partners(h: Hunk): Map<number, number> {
  const out = new Map<number, number>();
  const lines = h.lines;
  let i = 0;
  while (i < lines.length) {
    if (lines[i]?.k !== '-') {
      i++;
      continue;
    }
    const delStart = i;
    while (i < lines.length && lines[i]?.k === '-') i++;
    const delEnd = i;
    // A "\ No newline" note may sit between the runs.
    if (lines[i]?.k === '\\') i++;
    const addStart = i;
    while (i < lines.length && lines[i]?.k === '+') i++;
    const pairs = Math.min(delEnd - delStart, i - addStart);
    for (let p = 0; p < pairs; p++) {
      out.set(delStart + p, addStart + p);
      out.set(addStart + p, delStart + p);
    }
  }
  return out;
}

/** Word spans for every paired line of a hunk, by line index. */
export function hunkWords(h: Hunk): Map<number, Span[]> {
  const out = new Map<number, Span[]>();
  for (const [i, j] of partners(h)) {
    if (out.has(i)) continue;
    const a = h.lines[i];
    const b = h.lines[j];
    if (!a || !b || a.k !== '-') continue;
    const w = wordDiff(a.t, b.t);
    // Lines that share nothing are clearer unmarked.
    if (w.a.some((s) => !s.changed && s.text.trim()) || w.b.some((s) => !s.changed && s.text.trim())) {
      out.set(i, w.a);
      out.set(j, w.b);
    }
  }
  return out;
}

export interface Side {
  line: DiffLine;
  /** The line's index in its hunk. */
  i: number;
}

export interface SbsRow {
  left: Side | null;
  right: Side | null;
}

/** Some rows of a hunk, drawn together. */
export interface RowBlock {
  from: number;
  to: number;
  /** How many rows come before it in the whole diff. */
  at: number;
}

/** Each hunk's rows in blocks of `size`: a block the browser needn't show
 * costs it nothing, and one that is drawn isn't gone through again. */
export function rowBlocks(sizes: number[], size: number): RowBlock[][] {
  let at = 0;
  return sizes.map((n) => {
    const out: RowBlock[] = [];
    for (let from = 0; from < n; from += size) out.push({ from, to: Math.min(n, from + size), at: at + from });
    at += n;
    return out;
  });
}

/** Whether two reads of a file's diff show the same. A submodule's says
 * more than its lines do. */
export function sameDiff(a: DiffFile, b: DiffFile): boolean {
  return a.key === b.key && a.path === b.path && a.status === b.status && a.truncated === b.truncated && !a.submodule && !b.submodule;
}

/** Rows for side by side: context on both sides, removed lines on the left
 * facing added lines on the right. */
export function sideBySide(h: Hunk): SbsRow[] {
  const rows: SbsRow[] = [];
  const lines = h.lines;
  let i = 0;
  while (i < lines.length) {
    const l = lines[i] as DiffLine;
    if (l.k === ' ') {
      rows.push({ left: { line: l, i }, right: { line: l, i } });
      i++;
      continue;
    }
    if (l.k === '\\') {
      // Belongs to the side of the line before it.
      const prev = rows[rows.length - 1];
      const side = lines[i - 1]?.k === '+' ? 'right' : 'left';
      if (prev && !prev[side]) prev[side] = { line: l, i };
      else rows.push(side === 'left' ? { left: { line: l, i }, right: null } : { left: null, right: { line: l, i } });
      i++;
      continue;
    }
    const dels: Side[] = [];
    const adds: Side[] = [];
    while (i < lines.length && (lines[i]?.k === '-' || (lines[i]?.k === '\\' && lines[i - 1]?.k === '-'))) {
      dels.push({ line: lines[i] as DiffLine, i });
      i++;
    }
    while (i < lines.length && (lines[i]?.k === '+' || (lines[i]?.k === '\\' && lines[i - 1]?.k === '+'))) {
      adds.push({ line: lines[i] as DiffLine, i });
      i++;
    }
    const n = Math.max(dels.length, adds.length);
    for (let p = 0; p < n; p++) rows.push({ left: dels[p] ?? null, right: adds[p] ?? null });
  }
  return rows;
}

/** A line can be staged, unstaged or discarded on its own. */
export const selectable = (l: DiffLine | undefined): boolean => l?.k === '+' || l?.k === '-';

export const lineKey = (h: number, l: number): string => `${h}:${l}`;

/** The selection as braidd wants it: [hunk, line] pairs, in order. */
export function selectionPairs(sel: Iterable<string>): [number, number][] {
  const out: [number, number][] = [];
  for (const k of sel) {
    const [h, l] = k.split(':').map(Number);
    if (Number.isInteger(h) && Number.isInteger(l)) out.push([h as number, l as number]);
  }
  return out.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
}

/** The daemon sent only the start of this hunk (a very long diff). */
export function isCut(h: Hunk): boolean {
  let o = 0;
  let n = 0;
  for (const l of h.lines) {
    if (l.k === ' ' || l.k === '-') o++;
    if (l.k === ' ' || l.k === '+') n++;
  }
  return o < h.old_lines || n < h.new_lines;
}

/** Every changed line of one hunk. */
export function hunkPairs(f: DiffFile, h: number): [number, number][] {
  const hunk = f.hunks[h];
  if (!hunk) return [];
  const out: [number, number][] = [];
  hunk.lines.forEach((l, i) => {
    if (selectable(l)) out.push([h, i]);
  });
  return out;
}

/** The changed lines from one line to another, inclusive, in file order:
 * what shift-click selects. */
export function rangeKeys(f: DiffFile, from: [number, number], to: [number, number]): string[] {
  const [a, b] = from[0] < to[0] || (from[0] === to[0] && from[1] <= to[1]) ? [from, to] : [to, from];
  const out: string[] = [];
  for (let h = a[0]; h <= b[0]; h++) {
    const hunk = f.hunks[h];
    if (!hunk) continue;
    const start = h === a[0] ? a[1] : 0;
    const end = h === b[0] ? b[1] : hunk.lines.length - 1;
    for (let l = start; l <= end; l++) if (selectable(hunk.lines[l])) out.push(lineKey(h, l));
  }
  return out;
}

export interface Counted {
  added: number;
  removed: number;
}

export function countLines(f: DiffFile): Counted {
  if (f.whole) return { added: f.whole[0], removed: f.whole[1] };
  let added = 0;
  let removed = 0;
  for (const h of f.hunks)
    for (const l of h.lines) {
      if (l.k === '+') added++;
      else if (l.k === '-') removed++;
    }
  return { added, removed };
}

/** How many of the selected lines are additions and removals. */
export function countSelected(f: DiffFile, pairs: [number, number][]): Counted {
  let added = 0;
  let removed = 0;
  for (const [h, l] of pairs) {
    const k = f.hunks[h]?.lines[l]?.k;
    if (k === '+') added++;
    else if (k === '-') removed++;
  }
  return { added, removed };
}

/** Lines containing `needle`, case-insensitive, in file order. */
export function findLines(f: DiffFile, needle: string): [number, number][] {
  const q = needle.toLowerCase();
  if (!q) return [];
  const out: [number, number][] = [];
  f.hunks.forEach((h, hi) =>
    h.lines.forEach((l, li) => {
      if (l.k !== '\\' && l.t.toLowerCase().includes(q)) out.push([hi, li]);
    }),
  );
  return out;
}

/** The next hunk after `current` (or before, with `dir` -1), wrapping. */
export function stepHunk(count: number, current: number, dir: 1 | -1): number {
  if (count <= 0) return -1;
  if (current < 0) return dir === 1 ? 0 : count - 1;
  return (current + dir + count) % count;
}

/** Splits text at matches of `needle` for highlighting, case-insensitive. */
export function markMatches(text: string, needle: string): { text: string; hit: boolean }[] {
  if (!needle) return [{ text, hit: false }];
  const out: { text: string; hit: boolean }[] = [];
  const lower = text.toLowerCase();
  const q = needle.toLowerCase();
  let at = 0;
  for (;;) {
    const i = lower.indexOf(q, at);
    if (i < 0) break;
    if (i > at) out.push({ text: text.slice(at, i), hit: false });
    out.push({ text: text.slice(i, i + q.length), hit: true });
    at = i + q.length;
  }
  if (at < text.length) out.push({ text: text.slice(at), hit: false });
  return out.length ? out : [{ text, hit: false }];
}

const IMAGE = /\.(png|jpe?g|gif|bmp|webp|svg|ico|avif)$/i;
export const isImagePath = (p: string): boolean => IMAGE.test(p);
/** The one image format that is text too: shown as both. */
export const isSvgPath = (p: string): boolean => /\.svg$/i.test(p);

/** Why a file listed as changed has no lines to show, and whether showing
 * whitespace would bring some back. `file` is null when git left the file
 * out of the diff altogether. */
export function emptyReason(file: DiffFile | null, ws: Whitespace): { text: string; whitespace: boolean } {
  const says = (text: string) => ({ text, whitespace: false });
  if (file && file.old_mode && file.new_mode && file.old_mode !== file.new_mode) return says('Only the file’s mode changed.');
  if (ws !== 'none') {
    return {
      text: file?.status === 'R' ? 'Renamed. Any other change is whitespace, which is ignored here.' : 'Only whitespace changed, and it’s ignored here.',
      whitespace: true,
    };
  }
  if (file?.status === 'R') return says('Renamed, with no change to its content.');
  if (file?.status === 'A') return says('A new, empty file.');
  if (file?.status === 'D') return says('Deleted. It was empty.');
  return says('The content is the same on both sides.');
}

export interface SpacePart {
  text: string;
  /** What stands for it when whitespace is shown; null for other text. */
  mark: string | null;
}

/** Text cut at its whitespace, each run with the mark that is drawn over
 * it: the text itself stays as it is, so it copies as it is. */
export function spaceParts(text: string): SpacePart[] {
  const out: SpacePart[] = [];
  for (const [run] of text.matchAll(/ +|\t|\r|\u00a0|[^ \t\r\u00a0]+/g)) {
    const c = run[0];
    const mark = c === ' ' ? '·'.repeat(run.length) : c === '\t' ? '→' : c === '\r' ? 'CR' : c === '\u00a0' ? '°' : null;
    out.push({ text: run, mark });
  }
  return out;
}

/** Whether a line of a hunk ends in a line break: the last line of a file
 * may not, and git says so on the next line. */
export const endsLine = (h: Hunk, i: number): boolean => h.lines[i]?.k !== '\\' && h.lines[i + 1]?.k !== '\\';

/** Lines that differ only in how they end look the same: say what changed. */
export function endingsChange(f: DiffFile): string | null {
  const cr = (t: string): boolean => t.endsWith('\r');
  for (const h of f.hunks)
    for (const [i, j] of partners(h)) {
      const a = h.lines[i];
      const b = h.lines[j];
      if (a?.k !== '-' || !b || cr(a.t) === cr(b.t) || a.t.replace(/\r$/, '') !== b.t.replace(/\r$/, '')) continue;
      return cr(a.t) ? 'Line endings change from CRLF to LF.' : 'Line endings change from LF to CRLF.';
    }
  return null;
}

/** Which hunk this is, to tell its buttons from the others': "2 of 5,
 * lines 40–52", in the newer file's numbers unless only lines go. */
export function hunkName(f: DiffFile, h: number): string {
  const hunk = f.hunks[h];
  if (!hunk) return '';
  const nums = (key: 'o' | 'n'): number[] => hunk.lines.flatMap((l) => (selectable(l) && l[key] ? [l[key] as number] : []));
  const added = nums('n');
  const list = added.length ? added : nums('o');
  const [a, b] = [Math.min(...list), Math.max(...list)];
  const where = !list.length ? '' : `, ${added.length ? '' : 'removed '}${a === b ? `line ${a}` : `lines ${a}–${b}`}`;
  return `${h + 1} of ${f.hunks.length}${where}`;
}
