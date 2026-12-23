// What the Repository view's menus and dialogs offer, and what they send:
// each test goes from the menu item to the request braidd gets.
import { describe, expect, it } from 'vitest';
import { branchMenu } from '../src/lib/repo/menus.ts';
import { branch, client, refs, remote } from './support/client.ts';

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
