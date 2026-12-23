// Which lines of a file are meant, and in which version of it: line numbers
// only mean something together with the version they were counted in.

import { hunkPairs } from './diff.ts';
import type { DiffFile } from './types.ts';

export interface LineSpot {
  path: string;
  from: number;
  to: number;
  /** A commit, `WORK` (the file on disk) or `INDEX` (as staged). */
  rev: string;
}

/** The lines picked in a diff (or the hunk at `hunk`). Counted on the newer
 * side; when only removed lines are picked, on the older one, under the
 * name the file had there. */
export function pickedLines(
  file: DiffFile,
  picked: [number, number][],
  hunk: number,
  oldRev: string | null,
  newRev: string | null,
): LineSpot | null {
  const h = file.hunks[hunk];
  const pairs = picked.length ? picked : h ? hunkPairs(file, hunk) : [];
  const lines = pairs.map(([hi, li]) => file.hunks[hi]?.lines[li]);
  const span = (nums: number[], path: string, rev: string | null): LineSpot | null =>
    nums.length && rev ? { path, from: Math.min(...nums), to: Math.max(...nums), rev } : null;
  const now = lines.map((l) => l?.n).filter((n): n is number => !!n);
  if (now.length) return span(now, file.path, newRev);
  const was = lines.map((l) => l?.o).filter((n): n is number => !!n);
  return span(was, file.orig ?? file.path, oldRev);
}

/** The line to open the file at on disk: the first picked line that's still
 * there, else where its hunk begins. */
export function editorLine(file: DiffFile, picked: [number, number][], hunk: number): number | null {
  const spot = pickedLines(file, picked, hunk, null, 'WORK');
  if (spot) return spot.from;
  const h = file.hunks[picked[0]?.[0] ?? hunk];
  return h ? Math.max(1, h.new_start) : null;
}
