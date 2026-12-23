import { describe, expect, it } from 'vitest';
import { chosen, conflicts, hasMarkers, parseConflicts, resolveText, withBase, type ConflictPart } from '../src/lib/repo/conflict.ts';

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

describe('a file with Windows line ends', () => {
  const dos = two.replaceAll('\n', '\r\n');

  it('has its conflicts too, and keeps its line ends', () => {
    const parts = parseConflicts(dos);
    expect(conflicts(parts)).toMatchObject([{ oursLabel: 'HEAD', theirsLabel: 'feat/cart', ours: ['ours 1\r', 'ours 2\r'], theirs: ['theirs 1\r'] }]);
    expect(resolveText(parts, [null])).toBe(dos);
    expect(resolveText(parts, ['theirs'])).toBe('top\r\ntheirs 1\r\nbottom\r\n');
  });

  it('gets the base with them', () => {
    const diff3 = 'top\n<<<<<<< \nours 1\nours 2\n||||||| \nwas\n=======\ntheirs 1\n>>>>>>> \nbottom\n';
    expect(resolveText(withBase(parseConflicts(dos), diff3), ['base'])).toBe('top\r\nwas\r\nbottom\r\n');
  });
});

describe('what was there before', () => {
  const block = (ours: string[], theirs: string[], base?: string[]): string =>
    ['<<<<<<< a', ...ours, ...(base ? ['||||||| b', ...base] : []), '=======', ...theirs, '>>>>>>> c'].join('\n');
  const bases = (file: string, diff3: string | null) => conflicts(withBase(parseConflicts(file), diff3)).map((c) => (c.base ? [c.base.join(' '), c.wide] : null));

  it('is told without diff3 markers in the file', () => {
    const file = `top\n${block(['ONE'], ['uno'])}\nmid\n${block(['FIVE'], [])}\n`;
    const again = `top\n${block(['ONE'], ['uno'], ['one'])}\nmid\n${block(['FIVE'], [], ['five'])}\n`;
    expect(bases(file, again)).toEqual([['one', false], ['five', false]]);
    const parts = withBase(parseConflicts(file), again);
    expect(resolveText(parts, ['base', null])).toBe(`top\none\nmid\n${block(['FIVE'], [])}\n`);
    expect(resolveText(parts, [null, null])).toBe(file);
  });

  it('covers several conflicts that git shows as one with it', () => {
    const file = `${block(['ONE'], ['uno'])}\nsame\n${block(['FIVE'], ['cinq'])}`;
    const again = block(['ONE', 'same', 'FIVE'], ['uno', 'same', 'cinq'], ['one', 'five']);
    expect(bases(file, again)).toEqual([['one five', true], ['one five', true]]);
  });

  it('is nothing when both sides made the file', () => {
    expect(bases(`same\n${block(['a'], ['b'])}`, block(['same', 'a'], ['same', 'b'], []))).toEqual([['', false]]);
  });

  it('goes to the right conflict once others were resolved by hand', () => {
    const again = ['x', 'y'].map((n) => block([n], [`${n}2`], [`was ${n}`])).join('\nmid\n');
    expect(bases(`x\nmid\n${block(['y'], ['y2'])}`, again)).toEqual([['was y', false]]);
  });

  it('is left out when it could be more than one', () => {
    const again = ['one', 'two'].map((was) => block(['x'], ['y'], [was])).join('\nmid\n');
    expect(bases(`x\nmid\n${block(['x'], ['y'])}`, again)).toEqual([null]);
    expect(bases(`${block(['x'], ['y'])}\nmid\n${block(['x'], ['y'])}`, again)).toEqual([['one', false], ['two', false]]);
    expect(bases(block(['edited'], ['y']), again)).toEqual([null]);
    expect(bases(block(['x'], ['y']), null)).toEqual([null]);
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
    expect(resolveText(parseConflicts(three), [null])).toBe(three);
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
