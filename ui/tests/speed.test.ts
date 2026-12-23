import { render } from 'svelte/server';
import { afterEach, describe, expect, it, vi } from 'vitest';
import CommitList from '../src/lib/repo/components/CommitList.svelte';
import DiffView from '../src/lib/repo/components/DiffView.svelte';
import { rowBlocks, sameDiff } from '../src/lib/repo/diff.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';
import type { DiffFile, DiffLine, Hunk, LogCommit } from '../src/lib/repo/types.ts';

const hunk = (n: number, at: number): Hunk => ({
  header: `@@ -${at},${n} +${at},${n} @@`, old_start: at, old_lines: n, new_start: at, new_lines: n,
  lines: Array.from({ length: n }, (_, i): DiffLine => {
    const k = i % 4 === 1 ? '-' : i % 4 === 2 ? '+' : ' ';
    return { k, o: k === '+' ? null : at + i, n: k === '-' ? null : at + i, t: `  const value${i} = compute("${i}", ${i});` };
  }),
});
const file = (...hunks: Hunk[]): DiffFile =>
  ({ path: 'a.ts', orig: null, status: 'M', binary: false, image: false, key: 'k', truncated: false, old_mode: null, new_mode: null, old_size: null, new_size: null, submodule: null, hunks }) as unknown as DiffFile;
const count = (html: string, re: RegExp): number => html.match(re)?.length ?? 0;

describe('long lists and diffs', () => {
  afterEach(() => {
    repo.log = null;
    repo.diffLayout = 'inline';
  });

  it('draw the start of a 5,000-line diff first, with room for the rest', () => {
    const long = file(hunk(250, 1), hunk(4750, 400));
    const inline = render(DiffView, { props: { file: long } }).body;
    expect(count(inline, /data-line="/g)).toBe(200);
    expect(inline).toContain('data-line="0:199"');
    const kept = [...inline.matchAll(/min-height: (\d+)px/g)].reduce((n, m) => n + Number(m[1]), 0);
    expect(kept).toBe((5000 - 200) * 20);
    expect(inline).toContain('aria-busy="true"');
    // Both hunks have their header: n and N reach either.
    expect(count(inline, /data-hunk="/g)).toBe(2);
    repo.diffLayout = 'split';
    const split = render(DiffView, { props: { file: long } }).body;
    expect(count(split, /class="srow/g)).toBeLessThan(300);
    expect(count(split, /class="srow/g)).toBeGreaterThan(100);
    // A short one is whole at once.
    repo.diffLayout = 'inline';
    const short = render(DiffView, { props: { file: file(hunk(120, 1)) } }).body;
    expect(count(short, /data-line="/g)).toBe(120);
    expect(short).toContain('aria-busy="false"');
    expect(short).not.toContain('min-height');
  });

  it('come in blocks, counted from the top of the diff', () => {
    const at = (sizes: number[]): string[] => rowBlocks(sizes, 100).map((of) => of.map((x) => `${x.from}-${x.to}@${x.at}`).join(' '));
    expect(at([250, 100, 0, 3])).toEqual(['0-100@0 100-200@100 200-250@200', '0-100@250', '', '0-3@350']);
  });

  it('are left as they are when a diff read again says the same', () => {
    const a = file(hunk(3, 1));
    expect(sameDiff(a, { ...a, hunks: [...a.hunks] })).toBe(true);
    expect(sameDiff(a, { ...a, key: 'other' })).toBe(false);
    // All of it now, after its start.
    expect(sameDiff({ ...a, truncated: true }, a)).toBe(false);
  });

  it('keep only the commits in view in the page', () => {
    const commits = Array.from({ length: 5000 }, (_, i): LogCommit => ({
      sha: i.toString(16).padStart(40, '0'), parents: [], author: 'Ana', email: '', time: 0, subject: `commit ${i}`, refs: [], ai: false,
    }));
    repo.log = { commits, graph: commits.map(() => ({ lane: 0, color: 0, lines: [] })), width: 1, more: true, skip: 0, found: null, push: [], pull: [] };
    const html = render(CommitList).body;
    expect(count(html, /role="option"/g)).toBeGreaterThan(10);
    expect(count(html, /role="option"/g)).toBeLessThan(80);
  });
});

describe('opening a repo', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('asks for each part once, and lets nothing it opened with read again', async () => {
    const asked: string[] = [];
    const head = { sha: 'b'.repeat(40), parents: [], author: '', email: '', time: 0, subject: '', refs: [{ kind: 'branch', name: 'main', current: true }], ai: false, collapsed: 0 };
    const answers: Record<string, object> = {
      status: { files: [] },
      refs: { head: 'main', default_branch: 'main', branches: [], remotes: [], tags: [], stashes: [], worktrees: [], submodules: [] },
      log: { commits: [head], graph: [{ lane: 0, color: 0, lines: [] }], width: 1, more: false, skip: 0, found: null, push: [], pull: [] },
    };
    vi.stubGlobal('fetch', (url: string) => {
      const part = /\/r\/([a-z]+)/.exec(url)?.[1] ?? '';
      asked.push(part);
      return Promise.resolve(new Response(JSON.stringify(answers[part] ?? {}), { headers: { 'content-type': 'application/json' } }));
    });
    const before = repo.version;
    repo.open('w', 'r', null);
    await vi.waitFor(() => expect(repo.log).not.toBeNull());
    await new Promise((r) => setTimeout(r, 10));
    expect(repo.selected).toBe(head.sha);
    for (const part of ['state', 'status', 'refs', 'log']) expect(asked.filter((a) => a === part)).toHaveLength(1);
    // The details of HEAD's commit read again whenever this moves.
    expect(repo.version).toBe(before);
    await repo.refresh();
    expect(repo.version).toBe(before + 1);
  });
});
