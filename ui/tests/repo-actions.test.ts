// The words and choices behind the git client's actions: what a write that
// stopped says, what aborting puts back, and what each dialog offers.
import { describe, expect, it } from 'vitest';
import { versions } from '../src/lib/repo/conflict.ts';
import { dropAt, initialRows, preview, setAction, startPlan } from '../src/lib/repo/rebase.ts';
import { editorLine, pickedLines } from '../src/lib/repo/lines.ts';
import { abortText, spotText, stopText } from '../src/lib/repo/text.ts';
import type { Branch, Conflict, DiffFile, LogCommit, RepoState } from '../src/lib/repo/types.ts';

function state(over: Partial<RepoState> = {}): RepoState {
  return {
    root: '/w/web',
    head: { branch: 'main', sha: 'abcdef1234', detached: false, unborn: false },
    upstream: null,
    op: null,
    counts: { staged: 0, unstaged: 0, untracked: 0, conflicted: 0 },
    stashes: 0,
    ...over,
  };
}

const commit = (sha: string, parents: string[] = []): LogCommit => ({
  sha,
  parents,
  author: 'A',
  email: 'a@x',
  time: 0,
  subject: `Subject of ${sha}`,
  refs: [],
  ai: false,
});

const branch = (name: string, sha: string, over: Partial<Branch> = {}): Branch => ({
  name,
  sha,
  current: false,
  upstream: null,
  ahead: 0,
  behind: 0,
  gone: false,
  worktree: null,
  subject: '',
  time: 0,
  ...over,
});

describe('an operation that stops', () => {
  it('says why, and never that it finished', () => {
    expect(stopText('Rebase', 2)).toBe('Rebase stopped: 2 files have conflicts. Resolve them, then continue.');
    expect(stopText('Continue', 0)).toBe('Continue stopped part-way. Change what you need to, then continue or abort.');
  });

  it('names the branch an abort puts back, also while a rebase has HEAD detached', () => {
    const op = { kind: 'rebase' as const, step: 1, total: 2, head_name: 'feat/x', onto: 'f00', label: 'main', message: null };
    const rebasing = state({ head: { branch: null, sha: 'f00', detached: true, unborn: false }, op });
    expect(abortText(rebasing)).toMatch(/^Abort the rebase\? feat\/x goes back/);
    expect(abortText(state({ op: { ...op, kind: 'merge', head_name: null } }))).toMatch(/^Abort the merge\? main goes back/);
  });
});

describe('a conflict in a file that can’t be merged by line', () => {
  const c: Conflict = {
    path: 'logo.png',
    kind: 'UU',
    base: null,
    ours: null,
    theirs: null,
    merged: null, diff3: null,
    ours_label: 'main',
    theirs_label: 'feat/logo',
    binary: true,
    has_ours: true,
    has_theirs: true,
  };

  it('offers each side by its branch, though neither has text', () => {
    expect(versions(c)).toEqual([
      { take: 'ours', name: 'main' },
      { take: 'theirs', name: 'feat/logo' },
    ]);
  });

  it('offers only the side that still has the file', () => {
    expect(versions({ ...c, kind: 'DU', has_ours: false })).toEqual([{ take: 'theirs', name: 'feat/logo' }]);
  });
});

describe('other branches in an interactive rebase', () => {
  const rows = initialRows({ moves: false, onto: 'o', commits: [commit('a1'), commit('b2'), commit('c3')] }, [
    branch('part', 'b2'),
    branch('feat', 'c3', { current: true }),
    branch('elsewhere', 'a1', { worktree: '/w/elsewhere' }),
  ]);

  it('leaves out the branch being rebased and those checked out in another worktree', () => {
    expect(rows.map((r) => r.branches)).toEqual([[], ['part'], []]);
  });

  it('shows where each ends up, as braidd moves it', () => {
    const at = (r: typeof rows): string[][] => preview(r).map((c) => c.branches);
    expect(at(rows)).toEqual([[], ['part'], []]);
    expect(at(setAction(rows, 1, 'squash'))).toEqual([['part'], []]);
    expect(at(setAction(rows, 1, 'drop'))).toEqual([['part'], []]);
    expect(at(dropAt(startPlan(rows), 1, 0).rows)).toEqual([['part'], [], []]);
  });
});

describe('the lines picked in a diff', () => {
  // Old lines 10-12 became new lines 20-21: 11 and 12 gone, 21 added.
  const file: DiffFile = {
    path: 'new.ts',
    orig: 'old.ts',
    status: 'R',
    binary: false,
    image: false,
    old_mode: null,
    new_mode: null,
    old_size: null,
    new_size: null,
    submodule: null,
    truncated: false,
    key: 'k',
    hunks: [
      {
        header: '@@ -10,3 +20,2 @@',
        old_start: 10,
        old_lines: 3,
        new_start: 20,
        new_lines: 2,
        lines: [
          { k: ' ', o: 10, n: 20, t: 'a' },
          { k: '-', o: 11, n: null, t: 'b' },
          { k: '-', o: 12, n: null, t: 'c' },
          { k: '+', o: null, n: 21, t: 'd' },
        ],
      },
    ],
  };

  it('are counted in the newer version, never mixed with the older', () => {
    expect(pickedLines(file, [[0, 1], [0, 3]], 0, 'old', 'WORK')).toEqual({ path: 'new.ts', from: 21, to: 21, rev: 'WORK' });
    expect(pickedLines(file, [], 0, 'old', 'new')).toEqual({ path: 'new.ts', from: 21, to: 21, rev: 'new' });
  });

  it('are counted in the older one, by its name there, when all of them are gone', () => {
    expect(pickedLines(file, [[0, 1], [0, 2]], 0, 'INDEX', 'WORK')).toEqual({ path: 'old.ts', from: 11, to: 12, rev: 'INDEX' });
    expect(pickedLines(file, [[0, 1]], 0, null, 'new')).toBeNull();
    expect(editorLine(file, [[0, 1]], 0)).toBe(20);
  });

  it('say which version they were counted in', () => {
    expect(spotText({ from: 4, to: 4, rev: 'HEAD' })).toBe('line 4');
    expect(spotText({ from: 4, to: 9, rev: 'WORK' })).toBe('lines 4–9 on disk');
    expect(spotText({ from: 4, to: 9, rev: '0123456789abcdef' })).toBe('lines 4–9 at 0123456');
  });
});
