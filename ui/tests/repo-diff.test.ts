import { describe, expect, it } from 'vitest';
import {
  countLines,
  countSelected,
  findLines,
  hunkPairs,
  hunkWords,
  lineKey,
  markMatches,
  partners,
  rangeKeys,
  selectable,
  selectionPairs,
  sideBySide,
  stepHunk,
  wordDiff,
} from '../src/lib/repo/diff.ts';
import type { DiffFile, DiffLine, Hunk } from '../src/lib/repo/types.ts';

const l = (k: DiffLine['k'], t: string, o: number | null = null, n: number | null = null): DiffLine => ({ k, t, o, n });

function hunk(lines: DiffLine[]): Hunk {
  return { header: '@@ -1 +1 @@', old_start: 1, old_lines: 1, new_start: 1, new_lines: 1, lines };
}

function file(hunks: Hunk[]): DiffFile {
  return { path: 'a.ts', orig: null, status: 'M', binary: false, image: false, old_mode: null, new_mode: null, old_size: null, new_size: null, submodule: null, hunks, truncated: false, key: 'k' };
}

const h1 = hunk([
  l(' ', 'const a = 1;', 1, 1),
  l('-', 'const total = price * qty;', 2, null),
  l('-', 'return total;', 3, null),
  l('+', 'const total = price * quantity;', null, 2),
  l('+', 'return round(total);', null, 3),
  l('+', 'log(total);', null, 4),
  l(' ', '}', 4, 5),
]);

describe('wordDiff', () => {
  it('marks only the words that changed', () => {
    const w = wordDiff('const total = price * qty;', 'const total = price * quantity;');
    expect(w.a.filter((s) => s.changed).map((s) => s.text)).toEqual(['qty']);
    expect(w.b.filter((s) => s.changed).map((s) => s.text)).toEqual(['quantity']);
    expect(w.a.map((s) => s.text).join('')).toBe('const total = price * qty;');
    expect(w.b.map((s) => s.text).join('')).toBe('const total = price * quantity;');
  });

  it('marks very long lines whole instead of comparing them', () => {
    const long = 'x '.repeat(500);
    const w = wordDiff(long, `${long}y`);
    expect(w.a).toEqual([{ text: long, changed: true }]);
  });
});

describe('partners and hunkWords', () => {
  it('pairs the i-th removed line with the i-th added line', () => {
    const p = partners(h1);
    expect(p.get(1)).toBe(3);
    expect(p.get(3)).toBe(1);
    expect(p.get(2)).toBe(4);
    expect(p.has(5)).toBe(false);
  });

  it('highlights words only on lines that share something', () => {
    const w = hunkWords(h1);
    expect(w.has(1)).toBe(true);
    expect(w.has(3)).toBe(true);
    expect(w.has(5)).toBe(false);
  });
});

describe('sideBySide', () => {
  it('puts context on both sides and removed lines facing added ones', () => {
    const rows = sideBySide(h1);
    expect(rows).toHaveLength(5);
    expect(rows[0]?.left?.line.t).toBe('const a = 1;');
    expect(rows[0]?.right?.line.t).toBe('const a = 1;');
    expect(rows[1]?.left?.i).toBe(1);
    expect(rows[1]?.right?.i).toBe(3);
    expect(rows[3]?.left).toBeNull();
    expect(rows[3]?.right?.line.t).toBe('log(total);');
    expect(rows[4]?.left?.line.t).toBe('}');
  });

  it('keeps a no-newline note on its side', () => {
    const rows = sideBySide(hunk([l('-', 'a', 1), l('\\', ' No newline at end of file'), l('+', 'b', null, 1)]));
    expect(rows[0]?.left?.line.t).toBe('a');
    expect(rows[0]?.right?.line.t).toBe('b');
    expect(rows.some((r) => r.left?.line.k === '\\')).toBe(true);
  });
});

describe('line selection', () => {
  const f = file([h1, hunk([l(' ', 'x', 1, 1), l('+', 'y', null, 2)])]);

  it('only changed lines can be picked', () => {
    expect(selectable(h1.lines[0])).toBe(false);
    expect(selectable(h1.lines[1])).toBe(true);
    expect(selectable(undefined)).toBe(false);
  });

  it('turns a selection into sorted [hunk, line] pairs', () => {
    expect(selectionPairs(new Set([lineKey(1, 1), lineKey(0, 3), lineKey(0, 1)]))).toEqual([
      [0, 1],
      [0, 3],
      [1, 1],
    ]);
  });

  it('selects every changed line of a hunk', () => {
    expect(hunkPairs(f, 0)).toEqual([
      [0, 1],
      [0, 2],
      [0, 3],
      [0, 4],
      [0, 5],
    ]);
    expect(hunkPairs(f, 9)).toEqual([]);
  });

  it('selects a range across hunks, either way round', () => {
    const forward = rangeKeys(f, [0, 4], [1, 1]);
    expect(forward).toEqual(['0:4', '0:5', '1:1']);
    expect(rangeKeys(f, [1, 1], [0, 4])).toEqual(forward);
  });

  it('counts what is picked', () => {
    expect(countSelected(f, [[0, 1], [0, 3], [0, 4]])).toEqual({ added: 2, removed: 1 });
    expect(countLines(f)).toEqual({ added: 4, removed: 2 });
  });
});

describe('finding and moving', () => {
  const f = file([h1]);
  it('finds lines case-insensitively', () => {
    expect(findLines(f, 'TOTAL')).toEqual([
      [0, 1],
      [0, 2],
      [0, 3],
      [0, 4],
      [0, 5],
    ]);
    expect(findLines(f, '')).toEqual([]);
  });

  it('splits text around matches', () => {
    expect(markMatches('Total total', 'total')).toEqual([
      { text: 'Total', hit: true },
      { text: ' ', hit: false },
      { text: 'total', hit: true },
    ]);
    expect(markMatches('abc', '')).toEqual([{ text: 'abc', hit: false }]);
  });

  it('steps between hunks, wrapping', () => {
    expect(stepHunk(3, -1, 1)).toBe(0);
    expect(stepHunk(3, -1, -1)).toBe(2);
    expect(stepHunk(3, 2, 1)).toBe(0);
    expect(stepHunk(3, 0, -1)).toBe(2);
    expect(stepHunk(0, 0, 1)).toBe(-1);
  });
});
