// The words and choices behind the git client's actions: what a write that
// stopped says, what aborting puts back, and what each dialog offers.
import { describe, expect, it } from 'vitest';
import { abortText, stopText } from '../src/lib/repo/text.ts';
import type { RepoState } from '../src/lib/repo/types.ts';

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
