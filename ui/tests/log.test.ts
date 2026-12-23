import { afterEach, describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import type { RepoApi } from '../src/lib/repo/api.ts';
import CommitList from '../src/lib/repo/components/CommitList.svelte';
import { defaultQuery, repo } from '../src/lib/repo/store.svelte.ts';
import type { Log, LogCommit, LogQuery } from '../src/lib/repo/types.ts';

const sha = (c: string): string => c.repeat(40);
const commit = (c: string, over: Partial<LogCommit> = {}): LogCommit => ({
  sha: sha(c), parents: [], author: 'Ana Lima', email: '', time: 0, subject: `commit ${c}`, refs: [], ai: false, ...over,
});
const answer = (commits: LogCommit[], over: Partial<Log> = {}): Log => ({
  commits, graph: commits.map(() => ({ lane: 0, color: 0, lines: [] })), width: 1, more: true, skip: 0, found: null, push: [], pull: [], ...over,
});

describe('a SHA in the search', () => {
  let asked: LogQuery[] = [];
  let next: Log = answer([]);
  const use = (): void => {
    repo.api = { repo: 'r', log: (q: LogQuery) => (asked.push({ ...q }), Promise.resolve(next)) } as unknown as RepoApi;
    repo.query = defaultQuery();
  };
  const settle = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

  afterEach(() => {
    repo.api = null;
    repo.log = null;
    repo.query = defaultQuery();
    repo.selected = null;
    repo.picked = [];
    asked = [];
  });

  it('picks the commit it names, and keeps it in the list once the search is cleared', async () => {
    use();
    next = answer([commit('a'), commit('f')], { skip: 5750, found: sha('f') });
    repo.setQuery({ q: 'ffffff1' });
    await settle();
    expect([repo.selected, repo.picked]).toEqual([sha('f'), [sha('f')]]);
    expect(render(CommitList).body).toContain('5,750 newer commits are above these.');
    // The person moves on; a refresh leaves them there.
    repo.selected = sha('a');
    await repo.loadLog();
    expect(repo.selected).toBe(sha('a'));
    repo.setQuery({ q: '', author: '', path: '', content: '' });
    expect(asked.at(-1)).toMatchObject({ q: '', at: sha('f') });
    repo.setQuery({ q: 'words' });
    expect(asked.at(-1)).toMatchObject({ q: 'words', at: '' });
  });

  it('starts at the commit the person is on, unless they picked one or search', async () => {
    use();
    const head = { refs: [{ kind: 'branch' as const, name: 'main', current: true }] };
    next = answer([commit('a'), commit('b', head)], { graph: null });
    repo.setQuery({ q: 'words' });
    await settle();
    expect(repo.selected).toBeNull();
    next = answer([commit('a'), commit('b', head)]);
    repo.setQuery({ q: '' });
    await settle();
    expect([repo.selected, repo.picked]).toEqual([sha('b'), [sha('b')]]);
    // A commit made since moves HEAD, not the person.
    next = answer([commit('c', head), commit('b')]);
    await repo.loadLog();
    expect(repo.selected).toBe(sha('b'));
    repo.selected = null;
    next = answer([commit('a'), commit('c')]);
    await repo.loadLog();
    expect(repo.selected).toBe(sha('a'));
  });

  it('brings a commit shown from elsewhere into the list', async () => {
    use();
    next = answer([commit('a')]);
    await repo.loadLog();
    repo.showCommit(sha('a'));
    expect(asked.length).toBe(1);
    repo.showCommit(sha('b'));
    expect(asked.at(-1)).toMatchObject({ at: sha('b') });
  });
});
