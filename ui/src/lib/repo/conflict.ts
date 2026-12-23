// Merge conflicts: parses a file's conflict markers into plain text and
// conflict blocks, and writes the result back from the person's choices.

import type { Conflict } from './types.ts';

/** The whole versions a person can keep, named by branch: the sides that
 * have the file. */
export function versions(c: Conflict): { take: 'ours' | 'theirs'; name: string }[] {
  const out: { take: 'ours' | 'theirs'; name: string }[] = [];
  if (c.has_ours) out.push({ take: 'ours', name: c.ours_label || 'your branch' });
  if (c.has_theirs) out.push({ take: 'theirs', name: c.theirs_label || 'the incoming commit' });
  return out;
}

export interface TextPart {
  kind: 'text';
  lines: string[];
}

export interface ConflictPart {
  kind: 'conflict';
  ours: string[];
  /** What was there before both, or null when that can't be told. */
  base: string[] | null;
  /** The base covers more lines than this conflict: it can be read, but
   * taking it here would be wrong. */
  wide: boolean;
  theirs: string[];
  oursLabel: string;
  theirsLabel: string;
  /** The lines as they are in the file, markers included. */
  raw: string[];
}

export type Part = TextPart | ConflictPart;

export type Choice = 'ours' | 'theirs' | 'both' | 'both-theirs-first' | 'base' | 'neither';

const marker = (line: string, ch: string): string | null => {
  const m = ch.repeat(7);
  if (!line.startsWith(m)) return null;
  const rest = line.slice(7).replace(/\r$/, '');
  if (rest !== '' && !rest.startsWith(' ')) return null;
  return rest.trim();
};

/** Splits the text into parts. Markers that don't close are kept as text,
 * so nothing is ever lost. */
export function parseConflicts(text: string): Part[] {
  const lines = text.split('\n');
  const parts: Part[] = [];
  let plain: string[] = [];
  const flush = (): void => {
    if (plain.length) parts.push({ kind: 'text', lines: plain });
    plain = [];
  };
  let i = 0;
  while (i < lines.length) {
    const line = lines[i] as string;
    const oursLabel = marker(line, '<');
    if (oursLabel === null) {
      plain.push(line);
      i++;
      continue;
    }
    // Look for the rest of the block before committing to it.
    const ours: string[] = [];
    let base: string[] | null = null;
    const theirs: string[] = [];
    let j = i + 1;
    let section: 'ours' | 'base' | 'theirs' = 'ours';
    let theirsLabel: string | null = null;
    for (; j < lines.length; j++) {
      const l = lines[j] as string;
      if (section === 'ours' && marker(l, '|') !== null) {
        section = 'base';
        base = [];
        continue;
      }
      if (section !== 'theirs' && marker(l, '=') === '') {
        section = 'theirs';
        continue;
      }
      if (section === 'theirs') {
        const end = marker(l, '>');
        if (end !== null) {
          theirsLabel = end;
          break;
        }
      }
      if (section === 'ours') ours.push(l);
      else if (section === 'base') base?.push(l);
      else theirs.push(l);
    }
    if (theirsLabel === null) {
      // Unclosed: treat the opening line as text.
      plain.push(line);
      i++;
      continue;
    }
    flush();
    parts.push({ kind: 'conflict', ours, base, wide: false, theirs, oursLabel, theirsLabel, raw: lines.slice(i, j + 1) });
    i = j + 1;
  }
  flush();
  return parts;
}

/** Where `small` sits in `big` as one run: the first place at or after
 * `from`, or the last one that ends by `to`. -1 when it doesn't. */
function firstRun(small: string[], big: string[], from: number): number {
  for (let i = from; i + small.length <= big.length; i++) if (small.every((l, k) => big[i + k] === l)) return i;
  return -1;
}
function lastRun(small: string[], big: string[], to: number): number {
  for (let i = to - small.length; i >= 0; i--) if (small.every((l, k) => big[i + k] === l)) return i;
  return -1;
}

/** Gives each conflict in the file the lines from before both sides, from
 * the same merge done again with them (`diff3`). Git splits conflicts
 * finer without those lines, so one there can hold several here. A file
 * that was partly resolved by hand has fewer; a conflict that could be more
 * than one of those stays without, rather than get the wrong lines. */
export function withBase(parts: Part[], diff3: string | null): Part[] {
  if (diff3 === null) return parts;
  const here = conflicts(parts);
  const crlf = here.some((c) => c.raw[0]?.endsWith('\r')) && !diff3.includes('\r\n');
  const all = conflicts(parseConflicts(crlf ? diff3.replaceAll('\n', '\r\n') : diff3));

  const first: number[] = [];
  let at = { n: 0, ours: 0, theirs: 0 };
  for (const c of here) {
    let found = -1;
    for (let n = at.n; n < all.length && found < 0; n++) {
      const whole = all[n] as ConflictPart;
      const o = firstRun(c.ours, whole.ours, n === at.n ? at.ours : 0);
      const t = firstRun(c.theirs, whole.theirs, n === at.n ? at.theirs : 0);
      if (o < 0 || t < 0) continue;
      found = n;
      at = { n, ours: o + c.ours.length, theirs: t + c.theirs.length };
    }
    first.push(found);
  }
  const last: number[] = [];
  let end = { n: all.length - 1, ours: Infinity, theirs: Infinity };
  for (const c of here.toReversed()) {
    let found = -1;
    for (let n = end.n; n >= 0 && found < 0; n--) {
      const whole = all[n] as ConflictPart;
      const o = lastRun(c.ours, whole.ours, n === end.n ? Math.min(end.ours, whole.ours.length) : whole.ours.length);
      const t = lastRun(c.theirs, whole.theirs, n === end.n ? Math.min(end.theirs, whole.theirs.length) : whole.theirs.length);
      if (o < 0 || t < 0) continue;
      found = n;
      end = { n, ours: o, theirs: t };
    }
    last.unshift(found);
  }

  let i = 0;
  return parts.map((p) => {
    if (p.kind === 'text') return p;
    const n = first[i] ?? -1;
    const whole = n >= 0 && n === last[i] ? all[n] : undefined;
    i++;
    if (!whole?.base) return p;
    const same = whole.ours.length === p.ours.length && whole.theirs.length === p.theirs.length;
    return { ...p, base: whole.base, wide: whole.base.length > 0 && !same };
  });
}

export const conflicts = (parts: Part[]): ConflictPart[] =>
  parts.filter((p): p is ConflictPart => p.kind === 'conflict');

/** The lines a choice keeps. */
export function chosen(c: ConflictPart, choice: Choice): string[] {
  switch (choice) {
    case 'ours':
      return c.ours;
    case 'theirs':
      return c.theirs;
    case 'both':
      return [...c.ours, ...c.theirs];
    case 'both-theirs-first':
      return [...c.theirs, ...c.ours];
    case 'base':
      return c.base ?? [];
    case 'neither':
      return [];
  }
}

/** The file as the choices make it; undecided blocks keep their markers. */
export function resolveText(parts: Part[], choices: (Choice | null)[]): string {
  const out: string[] = [];
  let n = 0;
  for (const p of parts) {
    if (p.kind === 'text') {
      out.push(...p.lines);
      continue;
    }
    const choice = choices[n++] ?? null;
    out.push(...(choice ? chosen(p, choice) : p.raw));
  }
  return out.join('\n');
}

/** Whether text still holds a conflict marker block. */
export const hasMarkers = (text: string): boolean => conflicts(parseConflicts(text)).length > 0;
