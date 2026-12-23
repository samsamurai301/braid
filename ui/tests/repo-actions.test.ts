// The words and choices behind the git client's actions: what a write that
// stopped says, what aborting puts back, and what each dialog offers.
import { describe, expect, it } from 'vitest';
import { versions } from '../src/lib/repo/conflict.ts';
import { initialRows, move, preview, setAction } from '../src/lib/repo/rebase.ts';
import { abortText, stopText } from '../src/lib/repo/text.ts';
import type { Branch, Conflict, LogCommit, RepoState } from '../src/lib/repo/types.ts';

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
    merged: null,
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
  const rows = initialRows({ onto: 'o', commits: [commit('a1'), commit('b2'), commit('c3')] }, [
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
    expect(at(move(rows, 1, 0))).toEqual([['part'], [], []]);
  });
});
