import { describe, expect, it } from 'vitest';
import { authorship, percent } from '../src/lib/map/lens.ts';
import type { Palette, RGBA } from '../src/lib/map/palette.ts';
import { Pattern } from '../src/lib/map/renderer.ts';
import { styleOf } from '../src/lib/map/scene.ts';
import type { MapNode } from '../src/lib/types.ts';

const n = (lines: number, ai: number, mixed = 0, human = 0) => ({ lines, ai, mixed, human });

describe('the AI share lens', () => {
  it('takes whoever wrote most of the lines, and unknown wins a tie', () => {
    expect(authorship(n(10, 9))).toBe('ai');
    expect(authorship(n(10, 1))).toBe('unknown');
    expect(authorship(n(10, 5))).toBe('unknown');
    expect(authorship(n(10, 3, 4))).toBe('mixed');
    expect(authorship(n(10, 0, 0, 7))).toBe('human');
    expect(authorship(n(0, 0))).toBe('unknown');
    expect(percent(212, 558)).toBe(38);
    expect(percent(1, 0)).toBe(0);
  });

  it('draws authorship as colour plus pattern', () => {
    const c = (v: number): RGBA => [v, v, v, 1];
    const p: Palette = {
      surface: c(0), sunken: c(0), raised: c(1), regionA: c(0.9), regionB: c(0.8), line: c(0.5), lineStrong: c(0.4),
      accent: c(0.3), warn: c(0.2), crit: c(0.25), ink: c(0), lens: [c(0.1), c(0.2), c(0.3), c(0.4), c(0.5)],
      human: [0, 0, 1, 1], ai: [1, 0, 1, 1], mixed: [0.5, 0, 1, 1], unknown: [0.5, 0.5, 0.5, 1],
    };
    const file = (lines: number, ai: number, mixed = 0, human = 0): MapNode => ({
      id: 'f', kind: 'file', parent: 'r', name: 'a.ts', path: 'a.ts', lines, files: 1, changes: 0, binary: false,
      kids: 0, rect: [0, 0, 1, 1], ai, mixed, human,
    });
    expect(styleOf(file(10, 9), 2, false, 'ai', p)).toEqual({ fill: p.ai, pattern: Pattern.hatch });
    expect(styleOf(file(10, 1, 8), 2, false, 'ai', p)).toEqual({ fill: p.mixed, pattern: Pattern.dots });
    expect(styleOf(file(10, 0, 0, 9), 2, false, 'ai', p)).toEqual({ fill: p.human, pattern: Pattern.solid });
    expect(styleOf(file(10, 0), 2, false, 'ai', p)).toEqual({ fill: p.unknown, pattern: Pattern.hollow });
    // The Changes lens never uses the authorship patterns.
    expect(styleOf(file(10, 9), 2, false, 'changes', p).pattern).toBe(Pattern.solid);
    // An open folder keeps its paper.
    const folder = { ...file(10, 9), kind: 'folder' as const };
    expect(styleOf(folder, 1, true, 'ai', p)).toEqual({ fill: p.regionA, pattern: Pattern.solid });
  });
});
