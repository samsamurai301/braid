import { afterEach, describe, expect, it, vi } from 'vitest';
import { render } from 'svelte/server';
import type { RepoApi } from '../src/lib/repo/api.ts';
import { stashPush } from '../src/lib/repo/actions.ts';
import ChangesView from '../src/lib/repo/components/ChangesView.svelte';
import { changeMenu, changesMenu } from '../src/lib/repo/menus.ts';
import { menuFor, pick } from '../src/lib/repo/picks.ts';
import { repo, type MenuItem } from '../src/lib/repo/store.svelte.ts';
import type { FileStatus } from '../src/lib/repo/types.ts';

const file = (path: string, index: FileStatus['index'], work: FileStatus['work'], orig: string | null = null): FileStatus => ({ path, orig, index, work, conflict: null, submodule: false });
const labels = (items: MenuItem[]): string[] => items.flatMap((i) => ('label' in i ? [i.label] : []));

describe('picking several changed files', () => {
  const sent: [string, object][] = [];
  afterEach(() => {
    repo.api = null;
    repo.dialog = null;
    repo.files = [];
    sent.length = 0;
    vi.restoreAllMocks();
  });

  it('works with shift and ⌘, and a right click keeps what is picked', () => {
    const list = ['a', 'b', 'c', 'd'];
    let p = pick(list, new Set(), null, 'b');
    p = pick(list, p.set, p.anchor, 'd', { shiftKey: true });
    expect([[...p.set], p.anchor]).toEqual([['b', 'c', 'd'], 'b']);
    // Shift again measures from where it started.
    p = pick(list, p.set, p.anchor, 'a', { shiftKey: true });
    expect([...p.set]).toEqual(['a', 'b']);
    p = pick(list, p.set, p.anchor, 'd', { metaKey: true });
    p = pick(list, p.set, p.anchor, 'a', { ctrlKey: true });
    expect([...p.set]).toEqual(['b', 'd']);
    expect(menuFor(list, p.set, 'd')).toEqual(['b', 'd']);
    expect(menuFor(list, p.set, 'c')).toEqual(['c']);
  });

  it('stashes those files, new ones and both sides of them', async () => {
    vi.spyOn(repo, 'refresh').mockResolvedValue(undefined);
    repo.api = { post: (path: string, body: object) => (sent.push([path, body]), Promise.resolve({ ok: true, conflicts: [] })) } as unknown as RepoApi;
    repo.files = [file('a.ts', 'M', 'M'), file('new.ts', '?', '?'), file('b.ts', '.', 'M'), file('to.ts', 'R', '.', 'from.ts')];
    const menu = changesMenu(repo.files.slice(0, 2), 'work');
    expect(labels(menu)).toEqual(['Stage 2 files', 'Discard changes in 2 files…', 'Stash 2 files…', 'Copy as patch', 'Save as patch…', 'Copy paths']);
    expect(labels(changesMenu([file('x', '?', '?'), file('y', '?', '?')], 'work'))).toContain('Delete 2 files…');
    expect(labels(changesMenu(repo.files.slice(2), 'index'))).toContain('Unstage 2 files');
    expect(labels(changeMenu('a.ts', 'index', false))).toContain('Stash this file…');

    const it = menu.find((i) => 'label' in i && i.label === 'Stash 2 files…');
    if (it && 'run' in it) it.run();
    expect(repo.dialog?.fields.map((f) => f.id)).toEqual(['message', 'keep_index', 'both']);
    expect(repo.dialog?.submit({})).toBe('Stash 2 files');
    await repo.dialog?.run({ message: ' wip ', keep_index: false });
    expect(sent).toEqual([['stash/push', { message: 'wip', paths: ['a.ts', 'new.ts'], untracked: true, keep_index: false }]]);
    stashPush();
    expect(repo.dialog?.fields.map((f) => f.id)).toEqual(['message', 'untracked', 'keep_index']);
    expect(render(ChangesView).body).toContain('Stash all…');
  });

  it('lets a commit wait for what is being staged, and for the list to show it', async () => {
    const order: string[] = [];
    let staged = (): void => {};
    vi.spyOn(repo, 'refresh').mockImplementation(() => {
      order.push('list read');
      return Promise.resolve();
    });
    await repo.idle();
    repo.api = { post: () => new Promise((done) => (staged = () => (order.push('staged'), done({ ok: true, conflicts: [] })))) } as unknown as RepoApi;
    void repo.write('Stage all', 'stage', { paths: [], all: true });
    const waited = repo.idle().then(() => order.push('idle'));
    await Promise.resolve();
    expect(order).toEqual([]);
    staged();
    await waited;
    expect(order).toEqual(['staged', 'list read', 'idle']);
  });
});
