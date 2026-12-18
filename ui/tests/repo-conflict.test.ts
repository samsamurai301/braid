import { describe, expect, it } from 'vitest';
import { chosen, conflicts, hasMarkers, parseConflicts, resolveText, type ConflictPart } from '../src/lib/repo/conflict.ts';

const two = ['top', '<<<<<<< HEAD', 'ours 1', 'ours 2', '=======', 'theirs 1', '>>>>>>> feat/cart', 'bottom', ''].join('\n');
const three = ['<<<<<<< main', 'a', '||||||| base', 'b', '=======', 'c', '>>>>>>> topic', ''].join('\n');

describe('parseConflicts', () => {
  it('splits text and conflict blocks with their labels', () => {
    const parts = parseConflicts(two);
    expect(parts.map((p) => p.kind)).toEqual(['text', 'conflict', 'text']);
    const c = parts[1] as ConflictPart;
    expect(c.ours).toEqual(['ours 1', 'ours 2']);
    expect(c.theirs).toEqual(['theirs 1']);
    expect(c.base).toBeNull();
    expect(c.oursLabel).toBe('HEAD');
    expect(c.theirsLabel).toBe('feat/cart');
  });

  it('reads the base with diff3 markers', () => {
    const [c] = conflicts(parseConflicts(three));
    expect(c?.base).toEqual(['b']);
    expect(c?.ours).toEqual(['a']);
    expect(c?.theirs).toEqual(['c']);
  });

  it('keeps a marker that never closes as text', () => {
    const parts = parseConflicts('a\n<<<<<<< HEAD\nb\n');
    expect(conflicts(parts)).toHaveLength(0);
    expect(resolveText(parts, [])).toBe('a\n<<<<<<< HEAD\nb\n');
  });

  it('ignores lines that only look like markers', () => {
    expect(conflicts(parseConflicts('<<<<<<<<< not a marker\n'))).toHaveLength(0);
  });
});

describe('resolveText', () => {
  it('writes the chosen side in place of each block', () => {
    const parts = parseConflicts(two);
    expect(resolveText(parts, ['ours'])).toBe('top\nours 1\nours 2\nbottom\n');
    expect(resolveText(parts, ['theirs'])).toBe('top\ntheirs 1\nbottom\n');
    expect(resolveText(parts, ['both-theirs-first'])).toBe('top\ntheirs 1\nours 1\nours 2\nbottom\n');
  });

  it('keeps undecided blocks with their markers, so the round trip is exact', () => {
    expect(resolveText(parseConflicts(two), [null])).toBe(two);
    expect(resolveText(parseConflicts(three), [null])).toBe(three.replace('||||||| base', '|||||||'));
    expect(hasMarkers(resolveText(parseConflicts(two), [null]))).toBe(true);
    expect(hasMarkers(resolveText(parseConflicts(two), ['ours']))).toBe(false);
  });

  it('chooses the base or nothing', () => {
    const [c] = conflicts(parseConflicts(three));
    expect(chosen(c as ConflictPart, 'base')).toEqual(['b']);
    expect(chosen(c as ConflictPart, 'neither')).toEqual([]);
    expect(chosen(c as ConflictPart, 'both')).toEqual(['a', 'c']);
  });
});
