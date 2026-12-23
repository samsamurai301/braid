import { describe, expect, it } from 'vitest';
import { staleChoices } from '../src/lib/repo/cleanup.ts';
import { linkify } from '../src/lib/repo/links.ts';
import { predictionText } from '../src/lib/repo/prediction.ts';
import { aiShare, busiest, level, monthLabel, share, topAuthors } from '../src/lib/repo/stats.ts';
import type { Stats } from '../src/lib/repo/types.ts';

describe('issue links', () => {
  const gh = [{ pattern: '#(\\d+)', url: 'https://github.com/acme/web/issues/$1' }];

  it('turns references into links and keeps the rest', () => {
    const p = linkify('Fix totals (#42), see #7.', gh);
    expect(p.map((x) => x.text).join('')).toBe('Fix totals (#42), see #7.');
    expect(p.filter((x) => x.url).map((x) => [x.text, x.url])).toEqual([
      ['#42', 'https://github.com/acme/web/issues/42'],
      ['#7', 'https://github.com/acme/web/issues/7'],
    ]);
  });

  it('takes the earliest match where patterns overlap, and ignores bad patterns', () => {
    const links = [...gh, { pattern: 'WEB-(\\d+)', url: 'https://jira.test/browse/WEB-$1' }, { pattern: '(', url: 'https://x' }];
    const p = linkify('WEB-12 and #3', links);
    expect(p.filter((x) => x.url).map((x) => x.text)).toEqual(['WEB-12', '#3']);
  });

  it('never makes a link that isn’t http or https', () => {
    expect(linkify('#1', [{ pattern: '#(\\d+)', url: 'javascript:alert($1)' }]).every((x) => !x.url)).toBe(true);
  });
});

describe('statistics', () => {
  const s: Stats = {
    commits: 40,
    ai_commits: 10,
    first: 1,
    last: 2,
    authors: Array.from({ length: 14 }, (_, i) => ({ name: `a${i}`, email: '', commits: 14 - i })),
    weekdays: [1, 9, 3, 0, 0, 0, 0],
    hours: Array.from({ length: 24 }, (_, h) => (h === 15 ? 8 : 1)),
    months: [{ month: '2026-11', commits: 30, ai: 10 }],
  };

  it('puts values on the five-step lens scale', () => {
    expect(level(0, 10)).toBe(0);
    expect(level(1, 10)).toBe(1);
    expect(level(10, 10)).toBe(5);
    expect(share(0, 10)).toBe(0);
    expect(share(1, 1000)).toBeCloseTo(0.02);
  });

  it('keeps the busiest authors and sums the others', () => {
    const t = topAuthors(s, 12);
    expect(t).toHaveLength(13);
    expect(t[12]).toEqual({ name: '2 others', commits: 3, others: true });
  });

  it('says the AI share and the busiest time', () => {
    expect(aiShare(s)).toBe(25);
    expect(busiest(s)).toBe('Busiest on Tuesdays, around 15:00.');
    expect(monthLabel('2026-11')).toBe('Nov 2026');
  });
});

describe('clean up branches', () => {
  it('ticks merged branches, leaves gone ones for the person, skips current and base', () => {
    const c = staleChoices({ into: 'main', merged: ['main', 'feat/a', 'wip'], gone: ['old', 'feat/a', 'wip'] }, 'wip');
    expect(c).toEqual([
      { name: 'feat/a', kind: 'merged', checked: true },
      { name: 'old', kind: 'gone', checked: false },
    ]);
  });
});

describe('conflict prediction', () => {
  const clean = { supported: true, clean: true, conflicts: [], at: null, total: 0, checked: 0 };

  it('names the branches and the files', () => {
    expect(predictionText('merge', 'feat/x', 'main', { ...clean, clean: false, conflicts: ['a.ts', 'b.ts'] })).toEqual({
      text: 'Merging feat/x into main will conflict in 2 files: a.ts, b.ts.',
      tone: 'warn',
    });
    expect(predictionText('merge', 'x', 'main', clean).text).toBe('No conflicts expected.');
    expect(predictionText('merge', 'x', 'main', { ...clean, supported: false, clean: false }).text).toBe('');
    const many = predictionText('cherry-pick', 'a'.repeat(40), 'main', { ...clean, clean: false, conflicts: ['1', '2', '3', '4', '5', '6'], total: 1, checked: 1 });
    expect(many.text).toBe('Cherry-picking aaaaaaa onto main will conflict in 6 files: 1, 2, 3, 4, and 2 more.');
  });

  it('names the commit a series stops at, and how far it looked', () => {
    const stop = { ...clean, clean: false, conflicts: ['a.ts'], at: { sha: 'b'.repeat(40), subject: 'Fix cart', step: 2 }, total: 5, checked: 2 };
    expect(predictionText('rebase', 'main', 'feat', stop).text).toBe('Rebasing feat onto main will stop at bbbbbbb “Fix cart”, commit 2 of 5, with conflicts in 1 file: a.ts.');
    expect(predictionText('rebase', null, 'main', stop).text).toContain('Rebasing main from the first commit will stop at');
    expect(predictionText('cherry-pick', '5 commits', 'main', stop).text).toContain('Cherry-picking 5 commits onto main will stop at');
    expect(predictionText('rebase', 'main', 'feat', { ...clean, total: 340, checked: 100 }).text).toBe('No conflicts expected in the first 100 of 340 commits.');
    expect(predictionText('rebase', 'main', 'feat', clean)).toEqual({ text: 'feat has no commits of its own to replay.', tone: undefined });
  });
});
