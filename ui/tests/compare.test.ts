import { afterEach, describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import type { RepoApi } from '../src/lib/repo/api.ts';
import RangeView from '../src/lib/repo/components/RangeView.svelte';
import { branchMenu, commitMenu, remoteBranchMenu, tagMenu } from '../src/lib/repo/menus.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';
import { compareNote } from '../src/lib/repo/text.ts';
import type { Comparison, RepoState } from '../src/lib/repo/types.ts';

const sha = (c: string): string => c.repeat(40);
const labels = (items: ReturnType<typeof branchMenu>): string[] => items.flatMap((i) => ('label' in i && !i.disabled ? [i.label] : []));

describe('comparing by name', () => {
  const asked: [string, string][] = [];
  const answer = (c: Partial<Comparison>): void => {
    repo.api = {
      compare: (from: string, to: string) => {
        asked.push([from, to]);
        return Promise.resolve({ from: sha('a'), to: sha('b'), only_from: 0, only_to: 0, ...c });
      },
    } as unknown as RepoApi;
    repo.state = { head: { branch: 'main', sha: sha('b'), detached: false, unborn: false }, op: null } as unknown as RepoState;
  };

  afterEach(() => {
    repo.api = null;
    repo.state = null;
    repo.compare = null;
    asked.length = 0;
  });

  it('reads from the older side: a tag to HEAD, HEAD to a branch with its own commits', async () => {
    answer({ only_to: 4 });
    await repo.compareWith('refs/tags/v1', 'v1');
    expect(asked).toEqual([['refs/tags/v1', 'HEAD']]);
    expect([repo.compare?.from.name, repo.compare?.to?.name]).toEqual(['v1', 'main']);
    expect(repo.compare && compareNote(repo.compare)).toBe('4 commits only in main');
    answer({ only_from: 1, only_to: 2 });
    await repo.compareWith('refs/heads/feat/x', 'feat/x');
    expect([repo.compare?.from.name, repo.compare?.to?.name]).toEqual(['main', 'feat/x']);
    expect(repo.compare && compareNote(repo.compare)).toBe('1 commit only in feat/x, 2 only in main');
    repo.swapCompare();
    expect([repo.compare?.from.name, repo.compare?.from.sha, repo.compare?.to?.name]).toEqual(['feat/x', sha('a'), 'main']);
  });

  it('compares with the files on disk, and picking a commit ends it', async () => {
    answer({});
    await repo.compareWith('refs/heads/old', 'old', true);
    expect(repo.compare).toMatchObject({ from: { name: 'old', sha: sha('a') }, to: null });
    const { body } = render(RangeView, { props: { base: sha('a'), disk: true, names: { base: 'old', sha: 'working tree' }, onstop: () => {} } });
    expect(body).toContain('aria-label="Comparing old with working tree"');
    expect(body).toContain('Stop comparing');
    expect(body).not.toContain('Swap');
    repo.showCommit(sha('c'));
    expect(repo.compare).toBeNull();
  });

  it('is in the menu of every branch, remote branch, tag and commit', () => {
    answer({});
    const want = ['Compare with main', 'Compare with the working tree'];
    const b = { name: 'x', sha: sha('c'), current: false, upstream: null, ahead: 0, behind: 0, gone: false, subject: '', time: 0, worktree: null };
    expect(labels(branchMenu(b))).toEqual(expect.arrayContaining(want));
    expect(labels(remoteBranchMenu({ name: 'x', full: 'origin/x', remote: 'origin', sha: sha('c'), subject: '', time: 0 } as never))).toEqual(expect.arrayContaining(want));
    expect(labels(tagMenu({ name: 'v1', sha: sha('c') } as never))).toEqual(expect.arrayContaining(want));
    const commit = { sha: sha('c'), parents: [], author: '', email: '', time: 0, subject: '', refs: [], ai: false };
    expect(labels(commitMenu(commit))).toEqual(expect.arrayContaining(want));
    // HEAD itself still compares with the working tree.
    expect(labels(commitMenu({ ...commit, sha: sha('b') }))).toContain('Compare with the working tree');
    expect(labels(commitMenu({ ...commit, sha: sha('b') }))).not.toContain('Compare with main');
  });
});
