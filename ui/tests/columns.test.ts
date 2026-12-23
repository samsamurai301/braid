import { afterEach, describe, expect, it, vi } from 'vitest';
import { render } from 'svelte/server';
import { clampSplit, fit, NO_COLUMNS, parseColumns, parseSplit, resetWidth, resize, toggleColumn, widthKey, widthOf } from '../src/lib/repo/columns.ts';
import CommitList from '../src/lib/repo/components/CommitList.svelte';
import { columnItems } from '../src/lib/repo/menus.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';
import type { LogCommit } from '../src/lib/repo/types.ts';

describe('the commit list’s columns', () => {
  afterEach(() => {
    repo.columns = NO_COLUMNS;
    repo.log = null;
    vi.unstubAllGlobals();
  });

  it('fit the list: the SHA goes first, then the author, then the date', () => {
    expect(fit(NO_COLUMNS, 40, 900)).toEqual({ shown: ['graph', 'author', 'date', 'sha'], template: '40px minmax(0, 1fr) 150px 104px 72px' });
    expect(fit(NO_COLUMNS, 40, 650).shown).toEqual(['graph', 'author', 'date']);
    expect(fit(NO_COLUMNS, 40, 480).shown).toEqual(['graph', 'date']);
    expect(fit(NO_COLUMNS, 40, 300).shown).toEqual(['graph']);
    expect(fit(resize(NO_COLUMNS, 'author', 400), 40, 900).shown).toEqual(['graph', 'author', 'date']);
  });

  it('resize within limits, by key the way the arrow points', () => {
    expect(widthOf(resize(NO_COLUMNS, 'sha', 9999), 'sha', 0)).toBe(360);
    expect(widthKey('graph', 100, 'ArrowRight', false)).toBe(108);
    expect(widthKey('author', 150, 'ArrowRight', false)).toBe(142);
    expect(widthKey('author', 150, 'ArrowLeft', true)).toBe(190);
    expect(widthKey('date', 104, 'Home', false)).toBe(64);
    expect(widthKey('date', 104, 'Enter', false)).toBeNull();
    expect(resetWidth(resize(NO_COLUMNS, 'date', 200), 'date')).toEqual(NO_COLUMNS);
  });

  it('are remembered, with the split, and bad values are not', () => {
    const kept = new Map<string, string>();
    vi.stubGlobal('localStorage', { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => kept.set(k, v) });
    const c = toggleColumn(resize(NO_COLUMNS, 'author', 220), 'sha');
    repo.setColumns(c);
    repo.setSplit(0.62);
    expect(parseColumns(kept.get('braid.columns') ?? null)).toEqual(c);
    expect(parseSplit(kept.get('braid.history-split') ?? null)).toBe(0.62);
    repo.setSplit(0.45);
    expect(parseColumns('{"widths":{"author":"x","sha":1},"hidden":["subject","date"]}')).toEqual({ widths: { sha: 64 }, hidden: ['date'] });
    expect(parseColumns('nonsense')).toEqual(NO_COLUMNS);
    expect([parseSplit(null), parseSplit('x'), clampSplit(2)]).toEqual([0.45, 0.45, 0.8]);
  });

  it('have a divider each and leave the rows when hidden', () => {
    const c: LogCommit = { sha: 'a'.repeat(40), parents: [], author: 'Ana Lima', email: '', time: 0, subject: 'one', refs: [], ai: false };
    repo.log = { commits: [c], graph: null, width: 0, more: false, skip: 0, found: null, push: [], pull: [] };
    const all = render(CommitList).body;
    for (const name of ['Graph', 'Author', 'Date', 'SHA']) expect(all).toContain(`aria-label="Width of the ${name} column"`);
    expect(all).toContain('Ana Lima</span>');
    const hide = columnItems().find((i) => 'label' in i && i.label === 'Hide author');
    if (hide && 'run' in hide) hide.run();
    const less = render(CommitList).body;
    expect(less).not.toContain('Width of the Author column');
    expect(less).not.toContain('Ana Lima</span>');
    expect(columnItems().some((i) => 'label' in i && i.label === 'Show author')).toBe(true);
  });
});
