import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { app } from '../src/lib/app.svelte.ts';
import { matches } from '../src/lib/palette.ts';
import { actionList } from '../src/lib/repo/actions.ts';
import type { RepoApi } from '../src/lib/repo/api.ts';
import { findActions, findThings } from '../src/lib/repo/find.ts';
import * as menus from '../src/lib/repo/menus.ts';
import { repo, type MenuItem } from '../src/lib/repo/store.svelte.ts';
import type { Branch, Log, LogCommit, Refs, RepoState } from '../src/lib/repo/types.ts';

const sha = (n: number): string => String(n).repeat(40);
const commit = (n: number, subject: string): LogCommit => ({ sha: sha(n), parents: [sha(n + 1)], author: 'Ana', email: 'a@b', time: 1, subject, refs: [], ai: false });
const branch = (name: string, current = false): Branch => ({ name, sha: sha(1), subject: 'Tip', time: 1, upstream: null, ahead: 0, behind: 0, gone: false, current, worktree: null });

const refs: Refs = {
  head: 'main',
  branches: [branch('feat/login'), branch('main', true)],
  remotes: [{ name: 'origin', url: 'u', push_url: null, branches: [{ remote: 'origin', name: 'feat/pay', full: 'origin/feat/pay', sha: sha(2), subject: 'Pay', time: 1 }] }],
  tags: [{ name: 'v1.2', sha: sha(3), annotated: false, message: null, time: 1 }],
  stashes: [{ index: 0, sha: sha(8), message: 'half done', time: 1 }],
  worktrees: [{ path: '/w/shop', branch: 'main', sha: sha(1), current: false, locked: false, prunable: false }],
  submodules: [{ path: 'libs/ui', sha: sha(4), url: null, state: 'ok' }],
} as unknown as Refs;

describe('finding things in the Repository view', () => {
  const asked: unknown[] = [];
  beforeEach(() => {
    repo.state = { head: { branch: 'main', sha: sha(1), detached: false }, upstream: null, op: null, counts: {} } as unknown as RepoState;
    repo.refs = refs;
    repo.log = { commits: [commit(1, 'Fix the total'), commit(2, 'Start')], graph: null, width: 0, more: false } as unknown as Log;
    repo.selected = sha(2);
    repo.files = [{ path: 'src/cart.ts', orig: null, index: '.', work: 'M', conflict: null, submodule: false }];
    repo.change = { path: 'src/cart.ts', from: 'work' };
    repo.api = {
      log: (q: { q: string }) => (asked.push(q.q), Promise.resolve({ commits: [commit(5, 'Old cart'), commit(6, 'Near it')], found: q.q.startsWith('555') ? sha(5) : null })),
      files: (q: string) => (asked.push(`files ${q}`), Promise.resolve({ files: ['src/cart.ts', 'src/list.ts'] })),
    } as unknown as RepoApi;
  });
  afterEach(() => {
    app.view = 'map';
    repo.api = null;
    repo.state = repo.refs = repo.log = null;
    repo.files = [];
    repo.selected = repo.change = repo.path = repo.dialog = null;
    repo.mode = 'history';
    asked.length = 0;
  });

  it('has every action of every menu', () => {
    const r = refs;
    const all: [string, MenuItem[]][] = [
      ['', menus.toolbarMore()],
      ['', menus.branchesMenu()],
      ['', menus.stashesMenu()],
      ['', menus.flowMenu()],
      [r.branches[0]?.name ?? '', menus.branchMenu(r.branches[0] as Branch)],
      ['main', menus.branchMenu(r.branches[1] as Branch)],
      ['origin', menus.remoteMenu('origin')],
      ['origin/feat/pay', menus.remoteBranchMenu(r.remotes[0]?.branches[0] as never)],
      ['v1.2', menus.tagMenu(r.tags[0] as never)],
      ['half done', menus.stashMenu(r.stashes[0] as never)],
      ['/w/shop', menus.worktreeMenu(r.worktrees[0] as never)],
      ['libs/ui', menus.submoduleMenu(r.submodules[0] as never)],
      ['Start', menus.commitMenu(commit(2, 'Start'))],
      ['src/cart.ts', menus.changeMenu('src/cart.ts', 'work', false)],
    ];
    let seen = 0;
    for (const [name, items] of all) {
      for (const it of items) {
        if (!('label' in it) || it.disabled) continue;
        // Typed as the menu says it, with what it's about.
        const label = it.label.replace(/…$/, '');
        const found = findActions(label.includes(name) ? label : `${name} ${label}`);
        expect(found.length, `${name}: ${it.label}`).toBeGreaterThan(0);
        seen++;
      }
    }
    expect(seen).toBeGreaterThan(80);
    const ids = findActions('a').map((a) => a.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it('puts what was typed first, and says what each is about', () => {
    expect(findActions('repository statistics').map((a) => a.label)).toEqual(['Repository statistics']);
    expect(findActions('delete feat/login')[0]?.label).toBe('Delete feat/login…');
    expect(findActions('login new tag')[0]).toMatchObject({ label: 'New tag here…', detail: 'Branch feat/login' });
    expect(findActions('stage every')[0]?.id).toBe('g:stage-all');
    expect(matches([{ label: 'Push main…' }, { label: 'Push' }, { label: 'Undo', detail: 'push' }], 'push').map((x) => x.label)).toEqual(['Push', 'Push main…', 'Undo']);
    expect(actionList().some((a) => a.id === 'g:co:feat/login')).toBe(true);
    app.workspaces = [{ id: 'w', name: 'W', root: '/w', repos: [{ id: 'one', name: 'web' }, { id: 'two', name: 'api' }] }] as unknown as typeof app.workspaces;
    app.ws = 'w';
    app.repo = 'one';
    findActions('go to api')[0]?.run();
    expect(app.repo).toBe('two');
    const compare = actionList().find((a) => a.id === 'g:compare');
    compare?.run();
    expect(repo.dialog?.submit({ from: 'v1.2', to: 'main' })).toBe('Compare v1.2 with main');
  });

  it('finds commits and files, and goes to them', async () => {
    const found = await findThings('cart');
    expect(found.map((f) => [f.kind, f.label])).toEqual([
      ['file', 'Changes in cart.ts'],
      ['file', 'History of list.ts'],
      ['commit', 'Old cart'],
      ['commit', 'Near it'],
    ]);
    found[1]?.run();
    expect([repo.mode, repo.path]).toEqual(['file', 'src/list.ts']);
    found[0]?.run();
    expect([repo.mode, repo.change]).toEqual(['changes', { path: 'src/cart.ts', from: 'work' }]);
    found[2]?.run();
    expect([repo.mode, repo.selected]).toEqual(['history', sha(5)]);
    // A SHA is one commit, not the ones around it.
    expect((await findThings('5555')).filter((f) => f.kind === 'commit').map((f) => f.label)).toEqual(['Old cart']);
    asked.length = 0;
    const blame = await findThings('blame cart');
    expect([asked, blame[0]?.label]).toEqual([['files cart'], 'Blame cart.ts']);
    blame[0]?.run();
    expect([repo.mode, repo.path]).toEqual(['blame', 'src/cart.ts']);
    expect(await findThings('c')).toEqual([]);
  });
});
