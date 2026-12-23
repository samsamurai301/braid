// What the Repository view's menus and dialogs offer, and what they send:
// each test goes from the menu item to the request braidd gets.
import { describe, expect, it, vi } from 'vitest';
import * as act from '../src/lib/repo/actions.ts';
import { actionList } from '../src/lib/repo/actions.ts';
import { branchesMenu, branchMenu, commitMenu, pickedMenu, remoteBranchMenu, remoteMenu, remotesMenu, stashMenu, submoduleMenu, submodulesMenu, tagMenu, toolbarMore } from '../src/lib/repo/menus.ts';
import { pickAll, pickedRows, pickedWords, rangePick, togglePick } from '../src/lib/repo/pick.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';
import { sidebar, visible, type TreeNode } from '../src/lib/repo/tree.ts';
import type { RemoteBranch, Submodule, UndoEntry } from '../src/lib/repo/types.ts';
import { app } from '../src/lib/app.svelte.ts';
import { branch, client, commit, refs, remote, state } from './support/client.ts';

describe('push', () => {
  const remotes = [remote('origin', ['main']), remote('fork', ['feat/x']), remote('fork/mirror', ['x'])];

  it('of a branch you’re not on goes to the branch it tracks, and leaves the tracking alone', async () => {
    const feat = branch('feat/x-local', 'f00', { upstream: 'fork/feat/x', ahead: 2 });
    client.show({ refs: { remotes, branches: [...refs().branches, feat] } });
    client.pick(branchMenu(feat), 'Push feat/x-local…');
    expect(client.button()).toBe('Push 2 commits to fork/feat/x');
    await client.submit();
    expect(client.sent).toEqual([
      { path: 'push', body: { remote: 'fork', branch: 'feat/x-local', to: 'feat/x', force: 'no', tags: false, set_upstream: false } },
    ]);
  });

  it('finds the remote even when one’s name begins with another’s', () => {
    const x = branch('x', 'f00', { upstream: 'fork/mirror/x' });
    client.show({ refs: { remotes, branches: [...refs().branches, x] } });
    client.pick(branchMenu(x), 'Push x…');
    expect(client.values()).toMatchObject({ remote: 'fork/mirror', to: 'x', upstream: false });
  });

  it('says what a branch tracks before pointing it elsewhere, also when that’s a branch here', () => {
    const z = branch('z', 'f00', { upstream: 'main' });
    client.show({ refs: { remotes, branches: [...refs().branches, z] } });
    client.pick(branchMenu(z), 'Push z…');
    expect(client.values()).toMatchObject({ remote: 'origin', to: 'z', upstream: false });
    expect(client.field('upstream')).toMatchObject({ help: 'z tracks main now.' });
  });

  it('of a branch that tracks nothing starts tracking what it pushes to', async () => {
    const y = branch('y', 'f00');
    client.show({ refs: { remotes, branches: [...refs().branches, y] } });
    client.pick(branchMenu(y), 'Push y…');
    await client.submit();
    expect(client.sent[0]?.body).toMatchObject({ remote: 'origin', branch: 'y', to: 'y', set_upstream: true });
  });
});

/** braidd's answer when some branches have commits of their own. */
const refuse = (lost: { name: string; commits: number }[]) => (body: Record<string, unknown>) =>
  body.force ? { body: { ok: true, activity: 'a' } } : { status: 409, body: { error: 'x', activity: 'a', unmerged: lost } };

describe('deleting branches', () => {
  it('asks again, with the count, before one with commits of its own goes', async () => {
    const x = branch('x', 'f00');
    client.show({ refs: { branches: [...refs().branches, x] } });
    client.on('branch/delete', refuse([{ name: 'x', commits: 2 }]));
    client.pick(branchMenu(x), 'Delete x…');
    await client.submit();
    expect(client.words()).toContain('x has 2 commits that no other branch has.');
    expect(repo.problem).toBeNull();
    await client.submit();
    expect(client.sent.map((s) => s.body)).toEqual([
      { names: ['x'], force: false, on_remotes: [] },
      { names: ['x'], force: true, on_remotes: [] },
    ]);
  });

  it('cleaning up deletes nothing until each unmerged one is decided', async () => {
    client.show();
    client.on('branches/stale', { body: { into: 'main', merged: ['a', 'b'], gone: ['c', 'd'] } });
    client.on('branch/delete', refuse([{ name: 'c', commits: 1 }, { name: 'd', commits: 3 }]));
    client.pick(branchesMenu(), 'Clean up branches…');
    await vi.waitFor(() => client.dialog);
    await client.submit({ 'b:c': true, 'b:d': true });
    expect(client.sent).toEqual([{ path: 'branch/delete', body: { names: ['a', 'b', 'c', 'd'], force: false, on_remotes: [] } }]);
    expect(client.button()).toBe('Delete 2 branches');
    await client.submit({ 'b:d': true });
    expect(client.sent[1]).toEqual({ path: 'branch/delete', body: { names: ['a', 'b', 'd'], force: true, on_remotes: [] } });
  });
});

describe('a branch and its copy on a remote', () => {
  const feat = branch('feat', 'f00', { upstream: 'origin/feat' });
  const show = (more = [feat]): void =>
    client.show({ refs: { remotes: [remote('origin', ['main', 'feat'])], branches: [branch('main', 'abc', { current: true, upstream: 'origin/main' }), ...more] } });

  it('are renamed together only when asked, saying what that does to others', async () => {
    show();
    client.pick(branchMenu(feat), 'Rename feat…');
    await expect(client.submit({ to: 'feat' })).rejects.toThrow('That’s its name already.');
    expect(client.words({ to: 'new' })).toBe('');
    expect(client.button({ to: 'new' })).toBe('Rename to new');
    expect(client.words({ to: 'new', remote: true })).toContain('origin/feat goes and origin/new takes its place');
    expect(client.button({ to: 'new', remote: true })).toBe('Rename to new here and on origin');
    await client.submit({ to: 'new', remote: true });
    expect(client.sent).toEqual([{ path: 'branch/rename', body: { from: 'feat', to: 'new', on_remote: 'origin/feat' } }]);
    expect(repo.notice).toBe('Renamed feat to new here and on origin.');
    show();
    client.pick(branchMenu(feat), 'Rename feat…');
    await client.submit({ to: 'new' });
    expect(client.sent[0]?.body).toEqual({ from: 'feat', to: 'new', on_remote: null });
  });

  it('are deleted together only when asked, also after the question about unmerged work', async () => {
    show();
    client.on('branch/delete', refuse([{ name: 'feat', commits: 2 }]));
    client.pick(branchMenu(feat), 'Delete feat…');
    expect(client.words()).toContain('Remote branches stay.');
    expect(client.words({ remote: true })).toContain('Everyone who uses origin loses it there.');
    expect(client.button({ remote: true })).toBe('Delete feat here and on origin');
    await client.submit({ remote: true });
    expect(client.words()).toContain('Braid can undo the deletion here, not on origin.');
    await client.submit();
    expect(client.sent.map((x) => x.body)).toEqual([
      { names: ['feat'], force: false, on_remotes: ['origin/feat'] },
      { names: ['feat'], force: true, on_remotes: ['origin/feat'] },
    ]);
  });

  it('are not offered together when another branch tracks that one, or it’s gone', () => {
    for (const br of [branch('from-main', 'f00', { upstream: 'origin/main' }), branch('old', 'f00', { upstream: 'origin/old', gone: true })]) {
      show([br]);
      client.pick(branchMenu(br), `Delete ${br.name}…`);
      expect(client.field('remote')).toBeUndefined();
      client.pick(branchMenu(br), `Rename ${br.name}…`);
      expect(client.field('remote')).toBeUndefined();
    }
  });
});

describe('a write that takes a while', () => {
  it('is cancelled by its own ID, and says it was, not that it failed', async () => {
    client.show({ refs: { remotes: [remote('origin', ['main'])] } });
    let end: (a: { status: number; body: unknown }) => void = () => {};
    client.on('push', () => new Promise((r) => (end = r)));
    client.on('/v1/activity/cancel', { body: { ok: true } });
    client.pick(branchMenu(branch('main', 'f00', { current: true })), 'Push main…');
    const done = client.submit();
    expect(repo.busy).toBe('Push');
    const [id] = client.activities;
    expect(id).toMatch(/^[A-Za-z0-9-]{8,64}$/);
    await repo.cancel();
    expect(client.sent[1]?.path).toBe(`/v1/activity/${id}/cancel`);
    expect(repo.busy).toBe('Push');
    end({ status: 409, body: { error: 'Cancelled.', cancelled: true, activity: id } });
    await done;
    expect(repo.busy).toBeNull();
    expect(repo.problem).toBeNull();
    expect(repo.notice).toBe('Push: cancelled.');
  });
});

describe('merge', () => {
  it('sends each choice as git takes it, and says what’s left to do', async () => {
    const feat = branch('feat', 'f00');
    const sent = async (how: string): Promise<Record<string, unknown> | undefined> => {
      client.show({ refs: { branches: [...refs().branches, feat] } });
      client.pick(branchMenu(feat), 'Merge feat into main');
      await client.submit({ how });
      return client.sent[0]?.body;
    };
    expect(await sent('auto')).toEqual({ rev: 'feat', ff: 'auto', squash: false, no_commit: false, message: null });
    expect(await sent('no')).toMatchObject({ ff: 'no', squash: false, no_commit: false });
    expect(await sent('only')).toMatchObject({ ff: 'only', squash: false, no_commit: false });
    expect(repo.notice).toBe('Merged feat into main.');
    expect(await sent('stop')).toMatchObject({ ff: 'no', squash: false, no_commit: true });
    expect(repo.mode).toBe('changes');
    expect(await sent('squash')).toMatchObject({ ff: 'auto', squash: true, no_commit: false });
    expect(repo.notice).toBe('The changes of feat are staged on main. Commit them to keep them.');
  });

  it('starts from the commit picked, never from the one you’re on', () => {
    client.show({ log: [commit('f00', [], { refs: [{ kind: 'branch', name: 'feat', current: false }] })] });
    const starts = (open: () => void, id: string): unknown => {
      open();
      return client.values()[id];
    };
    repo.selected = 'f00';
    expect(starts(act.merge, 'rev')).toBe('feat');
    expect(starts(act.newBranch, 'at')).toBe('f00');
    // A repo opens on this one: it says where you are, not what to merge.
    repo.selected = repo.state?.head.sha ?? null;
    expect(repo.selected).not.toBeNull();
    expect(starts(act.merge, 'rev')).toBe('');
    expect(starts(act.newBranch, 'at')).toBe('main');
  });
});

describe('undo', () => {
  const entry = (id: string, title: string, why: string | null = null): UndoEntry => ({ id, title, time: 0, available: !why, why });

  it('asks about the newest action, by its name', async () => {
    client.show();
    client.on('undo', (body) => ({ body: body.id ? { ok: true, activity: 'a' } : [entry('u2', 'Drop 1 stash'), entry('u1', 'Commit: x')] }));
    await repo.undo();
    expect(client.words()).toContain('Undo “Drop 1 stash”?');
    await client.submit();
    expect(client.sent).toEqual([{ path: 'undo', body: { id: 'u2' } }]);
  });

  it('shows them all when the newest can’t be, rather than picking another', async () => {
    client.show();
    client.on('undo', { body: [entry('u2', 'Check out feat', 'Something has changed since.'), entry('u1', 'Commit: x')] });
    await repo.undo();
    expect(repo.dialog).toBeNull();
    expect(repo.panel).toEqual({ kind: 'undo' });
    // Any of them, from the panel.
    repo.undoEntry(entry('u1', 'Commit: x'));
    await client.submit();
    expect(client.sent).toEqual([{ path: 'undo', body: { id: 'u1' } }]);
  });

  it('is in the palette, as the last action and as the list', () => {
    client.show();
    actionList().find((a) => a.label === 'Show what can be undone')?.run();
    expect(repo.panel).toEqual({ kind: 'undo' });
    expect(actionList().map((a) => a.label)).toContain('Undo the last git action');
  });
});

describe('the conflict warning', () => {
  const commit = (sha: string, parents: string[]) => ({ sha, parents, author: 'A', email: 'a@x', time: 0, subject: sha, refs: [], ai: false });
  const clean = { supported: true, clean: true, conflicts: [], at: null, total: 2, checked: 2 };
  const words = async (over = {}) => {
    client.words(over);
    await vi.waitFor(() => expect(client.words(over)).toMatch(/conflicts expected|will /));
    return client.words(over);
  };

  it('is there before a rebase', async () => {
    client.show({ state: { head: { ...state().head, branch: 'feat' } } });
    client.on('predict', { body: { ...clean, clean: false, conflicts: ['a.ts'], at: { sha: 'b2b2b2b2', subject: 'Fix cart', step: 2 } } });
    act.rebaseOnto('main');
    expect(await words()).toBe('Rebasing feat onto main will stop at b2b2b2b “Fix cart”, commit 2 of 2, with conflicts in 1 file: a.ts.');
    expect(client.asked.filter((u) => u.startsWith('predict'))).toEqual(['predict?op=rebase&rev=main']);
  });

  it('covers several commits, with the side of a merge that’s chosen', async () => {
    const log = [commit('c3', ['b2', 'x9']), commit('b2', ['a1']), commit('a1', [])];
    client.show({ log });
    client.on('predict', { body: clean });
    act.cherryPick(['c3', 'b2']);
    expect(await words({ mainline: '2' })).toBe('No conflicts expected.');
    act.revert(['b2']);
    await words();
    expect(client.asked.filter((u) => u.startsWith('predict')).map(decodeURIComponent)).toEqual([
      'predict?op=cherry-pick&revs=b2,c3&mainline=2',
      'predict?op=revert&revs=b2',
    ]);
  });
});

describe('every drag, by key', () => {
  const show = () =>
    client.show({
      refs: {
        branches: [...refs().branches, branch('feat', 'f00'), branch('develop', 'f00'), branch('away', 'f00', { worktree: '/w/away' })],
        remotes: [remote('origin', ['next'])],
      },
    });

  it('merges a branch into the one checked out, filled in', async () => {
    show();
    client.pick(branchMenu(branch('feat', 'f00')), 'Bring feat to another branch…');
    expect(client.field('to')).toMatchObject({ value: 'main', options: [{ value: 'main', label: 'main (checked out)' }, { value: 'develop', label: 'develop' }] });
    await client.submit();
    expect(client.sent).toEqual([]);
    expect(client.dialog.title).toBe('Merge into main');
    expect(client.field('rev')).toMatchObject({ value: 'feat' });
  });

  it('checks out another branch, then rebases it onto the one named', async () => {
    show();
    client.on('checkout', () => {
      client.now({ state: { head: { ...state().head, branch: 'develop' } } });
      return { body: { ok: true } };
    });
    client.pick(remoteBranchMenu(remote('origin', ['next']).branches[0] as RemoteBranch), 'Bring origin/next to another branch…');
    expect(client.words({ to: 'develop', how: 'rebase' })).toContain('Braid checks out develop, then you choose how rebasing develop onto origin/next goes');
    await client.submit({ to: 'develop', how: 'rebase' });
    expect(client.sent).toEqual([{ path: 'checkout', body: { rev: 'develop' } }]);
    expect(client.dialog.title).toBe('Rebase develop');
    expect(client.field('onto')).toMatchObject({ value: 'origin/next' });
  });

  it('fast-forwards a branch to the one picked for it, and not to itself', async () => {
    show();
    client.pick(branchMenu(branch('develop', 'f00')), 'Bring another branch to develop…');
    await expect(client.submit({ from: 'develop', how: 'ff' })).rejects.toThrow('Choose two different branches.');
    await client.submit({ from: 'feat', how: 'ff' });
    expect(client.sent).toEqual([{ path: 'branch/ff', body: { branch: 'develop', to: 'feat' } }]);
    expect(repo.notice).toBe('Fast-forwarded develop to feat.');
    expect(client.labels(branchMenu(branch('away', 'f00', { worktree: '/w/away' })))).not.toContain('Bring another branch to away…');
  });
});

describe('a checkout with local changes in the way', () => {
  const inTheWay = { status: 409, body: { error: 'Your changes to a.ts would be overwritten. Commit or stash them first.', in_the_way: ['a.ts'] } };
  const first = (then: object) => (body: Record<string, unknown>) => (body.stash ? { body: { activity: 'a1', ...then } } : inTheWay);

  it('asks, then takes them along', async () => {
    client.show({ refs: { branches: [...refs().branches, branch('feat', 'f00')] } });
    client.on('checkout', first({ ok: true }));
    client.pick(branchMenu(branch('feat', 'f00')), 'Check out feat');
    await vi.waitFor(() => expect(repo.dialog?.title).toBe('Take your changes to feat?'));
    expect(repo.problem).toBeNull();
    expect(client.words()).toContain('Nothing is checked out yet: feat has other versions of a.ts you changed.');
    await client.submit();
    expect(client.sent).toEqual([
      { path: 'checkout', body: { rev: 'feat' } },
      { path: 'checkout', body: { rev: 'feat', stash: true } },
    ]);
    expect(repo.notice).toBe('On feat now. Your changes came along.');
  });

  it('says where they don’t fit, and that the stash has them', async () => {
    client.show();
    client.on('branch/create', first({ ok: false, conflicts: ['a.ts'] }));
    act.newBranch('f00');
    await client.submit({ name: 'next' });
    expect(client.dialog.title).toBe('Take your changes to next?');
    await client.submit();
    expect(client.sent[1]?.body).toEqual({ name: 'next', at: 'f00', checkout: true, stash: true });
    expect(repo.notice).toBe('Created next. Your changes conflict in 1 file. They’re whole in the newest stash too: drop it once you’re done.');
  });

  it('goes on with the merge it was for', async () => {
    client.show({ refs: { branches: [...refs().branches, branch('feat', 'f00'), branch('develop', 'f00')] } });
    client.on('checkout', first({ ok: true }));
    client.pick(branchMenu(branch('feat', 'f00')), 'Bring feat to another branch…');
    await client.submit({ to: 'develop' });
    expect(client.dialog.title).toBe('Take your changes to develop?');
    client.now({ state: { head: { ...state().head, branch: 'develop' } } });
    await client.submit();
    expect(client.dialog.title).toBe('Merge into develop');
    expect(client.field('rev')).toMatchObject({ value: 'feat' });
  });
});

describe('a stash’s menu', () => {
  it('compares it with the files on disk', () => {
    client.show();
    const items = stashMenu({ index: 1, sha: 'f00', message: 'wip', time: 0 });
    client.pick(items, 'Compare with the files on disk');
    expect([repo.mode, repo.stash, repo.stashOnDisk]).toEqual(['stash', 1, true]);
    client.pick(items, 'Show changes');
    expect(repo.stashOnDisk).toBe(false);
  });
});

describe('submodules', () => {
  const lib: Submodule = { path: 'libs/core', sha: 'f00', state: 'ok' };
  const show = () => client.show({ refs: { remotes: [remote('origin'), remote('fork')], submodules: [lib] } });
  const missing = (list: object[]) => client.on('push/submodules', { body: { submodules: list } });

  it('are asked about before a push, for the remote that’s picked', async () => {
    show();
    missing([{ path: 'libs/core', commits: 2 }]);
    act.push();
    client.words();
    await vi.waitFor(() => expect(client.words()).toContain('libs/core has 2 commits that aren’t on its own remote. Push libs/core first'));
    expect(client.field('submodules')).toMatchObject({ tone: 'warn' });
    missing([]);
    client.words({ remote: 'fork' });
    await vi.waitFor(() => expect(client.asked.filter((x) => x.startsWith('push/submodules'))).toEqual(['push/submodules?remote=origin&branches=main', 'push/submodules?remote=fork&branches=main']));
    await vi.waitFor(() => expect(client.words({ remote: 'fork' }).trim()).toBe(''));
  });

  it('are asked about for several branches at once', async () => {
    show();
    missing([
      { path: 'libs/core', commits: 1 },
      { path: 'docs', commits: 3 },
    ]);
    act.pushBranches([branch('a', 'f00', { upstream: 'fork/a' }), branch('b', 'f00')]);
    client.words();
    await vi.waitFor(() => expect(client.words()).toContain('libs/core (1), docs (3). Push them first'));
    expect(client.asked).toEqual(expect.arrayContaining(['push/submodules?remote=fork&branches=a', 'push/submodules?remote=origin&branches=b']));
  });

  it('are left alone in a repo that has none', async () => {
    client.show({ refs: { remotes: [remote('origin')] } });
    act.push();
    expect(client.words().trim()).toBe('');
    await Promise.resolve();
    expect(client.asked).toEqual([]);
  });

  it('take their URL again, one or all', () => {
    show();
    client.pick(submoduleMenu(lib), 'Take its URL from .gitmodules');
    client.pick(submodulesMenu(), 'Take all URLs from .gitmodules');
    client.pick(submodulesMenu(), 'Update all');
    expect(client.sent).toEqual([
      { path: 'submodule', body: { action: 'sync', paths: ['libs/core'] } },
      { path: 'submodule', body: { action: 'sync', paths: [] } },
      { path: 'submodule', body: { action: 'update', paths: [] } },
    ]);
  });

  it('open as a repo of their own', async () => {
    show();
    client.on('submodule/open', { body: { repo: 'core', name: 'core', added: true } });
    client.on('/v1/workspaces', { body: [] });
    expect(submoduleMenu({ ...lib, state: 'uninitialized' })[0]).toMatchObject({ label: 'Open as its own repo', disabled: true });
    client.pick(submoduleMenu(lib), 'Open as its own repo');
    expect(client.words()).toContain('braid.toml lists it');
    await client.submit();
    expect(client.sent).toEqual([{ path: 'submodule/open', body: { path: 'libs/core' } }]);
    expect(app.repo).toBe('core');
    expect(repo.notice).toBe('core has a tab of its own now.');
  });
});

describe('testing a remote’s connection', () => {
  const says = (output: string) => ({ body: { ok: true, activity: 'a1', output } });
  const tryIt = async (over: Record<string, string>) => {
    const f = client.field('test');
    if (f?.kind !== 'test') throw new Error('The dialog has no test');
    return f.run(client.values(over));
  };

  it('from its menu', async () => {
    client.show({ refs: { remotes: [remote('origin')] } });
    client.on('remote/test', says('It answers, and has 2 branches.'));
    client.pick(remoteMenu('origin'), 'Test the connection to origin');
    await vi.waitFor(() => expect(repo.notice).toBe('origin answers, and has 2 branches.'));
    expect(client.sent).toEqual([{ path: 'remote/test', body: { name: 'origin' } }]);

    client.on('remote/test', { status: 500, body: { error: 'Git can’t reach the remote.' } });
    client.pick(remoteMenu('origin'), 'Test the connection to origin');
    await vi.waitFor(() => expect(repo.problem?.message).toBe('origin doesn’t answer. Git can’t reach the remote.'));
  });

  it('before it’s added', async () => {
    client.show();
    client.on('remote/test', says('It answers, and has no branches yet.'));
    act.addRemote();
    expect(await tryIt({})).toEqual({ ok: false, text: 'Give the remote’s URL first.' });
    expect(await tryIt({ url: ' /w/up.git ' })).toEqual({ ok: true, text: 'It answers, and has no branches yet.' });
    expect(client.sent).toEqual([{ path: 'remote/test', body: { url: '/w/up.git' } }]);
    client.on('remote/test', { status: 500, body: { error: 'Host key verification failed.' } });
    expect(await tryIt({ url: 'git@x:y.git' })).toEqual({ ok: false, text: 'Host key verification failed.' });
    expect(repo.problem).toBeNull();
  });

  it('while it’s edited: what’s typed, and the push URL when it’s another', async () => {
    const origin = remote('origin');
    client.show({ refs: { remotes: [origin] } });
    client.on('remote/test', (b) => (b.url === '/no' ? { status: 500, body: { error: 'Not there.' } } : says('It answers, and has 1 branch.')));
    act.editRemote('origin');
    await tryIt({});
    await tryIt({ url: '/w/a.git' });
    expect(client.sent.map((x) => x.body)).toEqual([{ name: 'origin' }, { url: '/w/a.git' }]);
    expect(await tryIt({ url: '/w/a.git', push_url: '/w/b.git' })).toEqual({ ok: true, text: 'It answers, and has 1 branch. Its push URL answers too.' });
    expect(await tryIt({ push_url: '/no' })).toEqual({ ok: false, text: 'Fetching works, but the push URL doesn’t: Not there.' });
  });

  it('leaves the dialog open when the remote can’t be added', async () => {
    client.show();
    client.on('remote/add', { status: 500, body: { error: 'Remote up already exists.' } });
    act.addRemote();
    await client.submit({ name: 'up', url: '/w/up.git' });
    expect(repo.dialog?.title).toBe('Add a remote');
  });
});

describe('fetching every repo', () => {
  const answer = (over: object) => ({ body: { ok: true, activity: 'a1', fetched: ['web', 'api'], failed: [], without_remotes: [], ...over } });

  it('says how many it fetched, and how many have no remote', async () => {
    client.show();
    client.on('/v1/fetch', answer({ without_remotes: ['docs'] }));
    client.pick(toolbarMore(), 'Fetch all repos');
    await vi.waitFor(() => expect(repo.notice).toBe('Fetched 2 repos. 1 repo has no remote.'));
    expect(client.sent).toEqual([{ path: '/v1/fetch', body: { ws: 'ws', prune: true } }]);
    expect(client.activities[0]).toBeTruthy();
  });

  it('names the ones that failed', async () => {
    client.show();
    client.on('/v1/fetch', answer({ ok: false, failed: [{ repo: 'docs', error: 'Git can’t reach the remote.' }] }));
    client.pick(remotesMenu(), 'Fetch all repos');
    await vi.waitFor(() => expect(repo.problem?.message).toBe('Fetched 2 of 3 repos. docs failed: Git can’t reach the remote.'));
    expect(repo.notice).toBeNull();
  });
});

describe('fetching in the background', () => {
  it('is off until someone picks how often', async () => {
    client.show();
    client.on('/v1/settings/git', (body) => ({ body: { fetch_every: body.fetch_every ?? null } }));
    client.pick(remotesMenu(), 'Fetch in the background…');
    await vi.waitFor(() => expect(repo.dialog).not.toBeNull());
    expect(client.field('every')).toMatchObject({ value: '0' });
    expect(client.words()).toBe('Braid contacts your remotes only when you ask it to.');
    expect(client.words({ every: '15' })).toContain('every repo in all your workspaces');
    expect(client.button({ every: '15' })).toBe('Fetch every 15 minutes');
    await client.submit({ every: '15' });
    expect(client.sent).toEqual([{ path: '/v1/settings/git', body: { fetch_every: 15 } }]);
    expect(repo.notice).toBe('Braid fetches every repo every 15 minutes now.');
  });

  it('keeps a time set by hand among the choices, and turns off', async () => {
    client.show();
    client.on('/v1/settings/git', (body) => ({ body: { fetch_every: 'fetch_every' in body ? body.fetch_every : 45 } }));
    client.pick(remotesMenu(), 'Fetch in the background…');
    await vi.waitFor(() => expect(repo.dialog).not.toBeNull());
    const every = client.field('every');
    expect(every).toMatchObject({ value: '45' });
    expect(every?.kind === 'select' && every.options.map((o) => o.label)).toEqual(['Never', 'Every 5 minutes', 'Every 15 minutes', 'Every 30 minutes', 'Every 45 minutes', 'Every hour']);
    await client.submit({ every: '0' });
    expect(client.sent).toEqual([{ path: '/v1/settings/git', body: { fetch_every: null } }]);
    expect(repo.notice).toBe('Braid doesn’t fetch in the background now.');
  });

  it('says why when the settings file can’t be read', async () => {
    client.show();
    client.on('/v1/settings/git', { status: 422, body: { error: '/h/settings.toml is not valid: expected `]`' } });
    client.pick(remotesMenu(), 'Fetch in the background…');
    await vi.waitFor(() => expect(repo.problem?.message).toBe('/h/settings.toml is not valid: expected `]`'));
    expect(repo.dialog).toBeNull();
  });
});

describe('a tag’s menu', () => {
  it('opens its details', () => {
    client.show();
    client.pick(tagMenu({ name: 'v1', sha: 'f00', annotated: true, message: 'One', time: 0 }), 'Details of v1');
    expect(repo.panel).toEqual({ kind: 'tag', name: 'v1' });
  });
});

describe('a commit’s menu', () => {
  const commit = (sha: string, parents: string[]) => ({ sha, parents, author: 'A', email: 'a@x', time: 0, subject: sha, refs: [], ai: false });

  it('edits from any commit on, the first one too', () => {
    client.show({ log: [commit('b2b2b2b2', ['a1a1a1a1']), commit('a1a1a1a1', [])] });
    client.pick(commitMenu(commit('b2b2b2b2', ['a1a1a1a1'])), 'Edit from this commit on…');
    expect(repo.rebase).toEqual({ onto: 'a1a1a1a1', label: 'a1a1a1a' });
    client.pick(commitMenu(commit('a1a1a1a1', [])), 'Edit from this commit on…');
    expect(repo.rebase).toEqual({ onto: null, label: 'the first commit' });
  });
});

describe('a worktree of a branch that exists', () => {
  const answer = (over: object) => ({ status: 201, body: { path: '/w/web.worktrees/feat-login', name: 'feat-login', branch: 'feat/login', ...over } });

  it('is asked for by that branch, here or on a remote, and shown', async () => {
    const here = branch('feat/login', 'f00');
    client.show({ refs: { branches: [...refs().branches, here], remotes: [remote('origin', ['main', 'topic'])] } });
    client.on('/v1/worktrees', answer({}));
    client.pick(branchMenu(here), 'Check out as a worktree…');
    expect(client.words()).toContain('feat/login is checked out in web.worktrees/feat-login.');
    await client.submit();
    expect(client.sent).toEqual([{ path: '/v1/worktrees', body: { ws: 'ws', repo: 'web', name: 'feat-login', from: null, branch: 'feat/login' } }]);
    expect(app.repoWt).toBe('/w/web.worktrees/feat-login');
    const rb = remote('origin', ['topic']).branches[0] as RemoteBranch;
    client.pick(remoteBranchMenu(rb), 'Check out as a worktree…');
    expect(client.words()).toContain('A new branch topic, tracking origin/topic,');
    await client.submit({ name: 'Review topic', show: false });
    expect(client.sent[1]?.body).toMatchObject({ name: 'Review topic', branch: 'origin/topic' });
  });

  it('keeps its question open when braidd refuses, and isn’t asked for twice', async () => {
    const feat = branch('feat', 'f00');
    client.show({ refs: { branches: [...refs().branches, feat, branch('busy', 'f00', { worktree: '/w/other' })], remotes: [remote('origin', ['busy'])] } });
    client.on('/v1/worktrees', { status: 409, body: { error: '/w/web.worktrees/feat already exists.' } });
    client.pick(branchMenu(feat), 'Check out as a worktree…');
    await client.submit();
    expect(client.dialog.title).toBe('Check out feat as a worktree');
    expect(repo.problem?.message).toContain('already exists');
    repo.dialog = null;
    client.pick(remoteBranchMenu(remote('origin', ['busy']).branches[0] as RemoteBranch), 'Check out as a worktree…');
    expect(repo.dialog).toBeNull();
    expect(repo.notice).toBe('busy is checked out in /w/other already.');
  });
});

describe('several rows of the sidebar', () => {
  const remotes = [remote('origin', ['main', 'a', 'b']), remote('fork', ['a'])];
  const branches = [
    branch('main', 'abc', { current: true, upstream: 'origin/main' }),
    branch('a', 'f01', { upstream: 'origin/a', behind: 2 }),
    branch('b', 'f02', { upstream: 'origin/b', ahead: 1, behind: 1 }),
    branch('c/d', 'f03'),
  ];
  const stashes = [0, 1, 2].map((index) => ({ index, sha: `s${index}`, message: `On main: ${index}`, time: 0 }));
  const tags = ['v2', 'v1'].map((name) => ({ name, sha: 'f00', annotated: false, message: '', time: 0 }));
  const rows = (): TreeNode[] => {
    client.show({ refs: { branches, remotes, stashes, tags } });
    const all = sidebar({ refs: refs({ branches, remotes, stashes, tags }), changes: 0, filter: '' });
    return visible(all, new Set(), true);
  };

  it('are picked one by one or as a range, one kind at a time', () => {
    const r = rows();
    // The row you're on comes along with the first pick.
    expect(togglePick(r, [], 'b:a', 'b:b')).toEqual(['b:a', 'b:b']);
    expect(togglePick(r, ['b:a', 'b:b'], 'b:b', 'b:a')).toEqual(['b:b']);
    expect(togglePick(r, ['b:a', 'b:b'], 'b:b', 't:v1')).toEqual(['t:v1']);
    expect(togglePick(r, [], 'history', 'b:a')).toEqual(['b:a']);
    expect(togglePick(r, ['b:a'], 'b:a', 'sec:tags')).toEqual(['b:a']);
    // Folders and other kinds in between are left out.
    expect(rangePick(r, 'b:c/d', 'b:b')).toEqual(['b:c/d', 'b:a', 'b:b']);
    expect(rangePick(r, 't:v2', 's:1:s1')).toEqual(['t:v2', 't:v1']);
    expect(pickAll(r, 'rb:origin/a')).toEqual(['rb:origin/a', 'rb:origin/b', 'rb:origin/main']);
    // What isn't there to see isn't acted on.
    expect(pickedRows(visible(sidebar({ refs: refs({ branches }), changes: 0, filter: '' }), new Set(['sec:branches'])), ['b:a', 'b:c/d']).map((x) => x.id)).toEqual(['b:a']);
    expect(pickedWords(pickedRows(r, ['b:a', 'b:b']))).toBe('2 branches picked');
  });

  it('push each to its own place, and the new ones where you say', async () => {
    const r = rows();
    client.pick(pickedMenu(pickedRows(r, ['b:a', 'b:b', 'b:c/d'])), 'Push 3 branches…');
    const places = client.field('places');
    expect(places?.kind === 'code' && typeof places.text === 'function' && places.text(client.values())).toBe(
      'c/d → origin/c/d (new)\na → origin/a (nothing new)\nb → origin/b (1 commit)',
    );
    await client.submit({ remote: 'fork' });
    expect(client.sent).toEqual([
      {
        path: 'push/branches',
        body: {
          branches: [
            { branch: 'c/d', remote: 'fork', to: 'c/d', track: true },
            { branch: 'a', remote: 'origin', to: 'a', track: false },
            { branch: 'b', remote: 'origin', to: 'b', track: false },
          ],
        },
      },
    ]);
  });

  it('fast-forward those that can, and delete unless you’re on one', async () => {
    const r = rows();
    client.pick(pickedMenu(pickedRows(r, ['b:a', 'b:b'])), 'Fast-forward 1 branch');
    expect(client.sent[0]).toEqual({ path: 'branch/ff', body: { branches: ['a'] } });
    client.pick(pickedMenu(pickedRows(r, ['b:a', 'b:b'])), 'Delete 2 branches…');
    await client.submit({ remote: true });
    expect(client.sent[1]?.body).toEqual({ names: ['a', 'b'], force: false, on_remotes: ['origin/a', 'origin/b'] });
    expect(client.labels(pickedMenu(pickedRows(r, ['b:main', 'b:a'])))).toContain('Can’t delete the branch you’re on');
  });

  it('of tags, stashes and remote branches go in one request each', async () => {
    const r = rows();
    client.pick(pickedMenu(pickedRows(r, ['t:v1', 't:v2'])), 'Push 2 tags…');
    await client.submit({ remote: 'fork' });
    client.pick(pickedMenu(pickedRows(r, ['t:v1', 't:v2'])), 'Delete 2 tags…');
    expect(client.words()).toContain('Delete v2, v1 from this repo?');
    await client.submit({ remote: true });
    client.pick(pickedMenu(pickedRows(r, ['s:0:s0', 's:2:s2'])), 'Drop 2 stashes…');
    await client.submit();
    client.pick(pickedMenu(pickedRows(r, ['rb:origin/a', 'rb:origin/b', 'rb:fork/a'])), 'Delete 3 remote branches…');
    expect(client.words()).toContain('Everyone who uses origin and fork loses them there, and Braid can’t undo it.');
    await client.submit();
    expect(client.sent).toEqual([
      { path: 'tag/push', body: { remote: 'fork', names: ['v2', 'v1'] } },
      { path: 'tag/delete', body: { names: ['v2', 'v1'], remote: 'origin' } },
      { path: 'stash/drop', body: { indexes: [0, 2], shas: ['s0', 's2'] } },
      { path: 'remote/delete-branch', body: { remote: 'origin', names: ['a', 'b'] } },
      { path: 'remote/delete-branch', body: { remote: 'fork', names: ['a'] } },
    ]);
  });
});
