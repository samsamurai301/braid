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
  /** Only with `merge.conflictStyle = diff3` or `zdiff3`. */
  base: string[] | null;
  theirs: string[];
  oursLabel: string;
  theirsLabel: string;
}

export type Part = TextPart | ConflictPart;

export type Choice = 'ours' | 'theirs' | 'both' | 'both-theirs-first' | 'base' | 'neither';

const marker = (line: string, ch: string): string | null => {
  const m = ch.repeat(7);
  if (!line.startsWith(m)) return null;
  const rest = line.slice(7);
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
      if (section !== 'theirs' && l === '=======') {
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
    parts.push({ kind: 'conflict', ours, base, theirs, oursLabel, theirsLabel });
    i = j + 1;
  }
  flush();
  return parts;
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

/** The conflict written back with its markers, for blocks not decided. */
function markers(c: ConflictPart): string[] {
  const out = [`<<<<<<< ${c.oursLabel}`.trimEnd(), ...c.ours];
  if (c.base) out.push('|||||||', ...c.base);
  out.push('=======', ...c.theirs, `>>>>>>> ${c.theirsLabel}`.trimEnd());
  return out;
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
    out.push(...(choice ? chosen(p, choice) : markers(p)));
  }
  return out.join('\n');
}

/** Whether text still holds a conflict marker block. */
export const hasMarkers = (text: string): boolean => conflicts(parseConflicts(text)).length > 0;
