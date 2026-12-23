// The app says when the git on this machine won't do, and asks again once
// it's been updated.
import { afterEach, expect, it, vi } from 'vitest';
import { app } from '../src/lib/app.svelte.ts';
import { client } from './support/client.ts';

afterEach(() => vi.unstubAllGlobals());

it('is asked for when the app starts', async () => {
  client.show();
  vi.stubGlobal('location', { hash: '', pathname: '/app/', search: '' });
  vi.stubGlobal('sessionStorage', { getItem: () => 'token' });
  client.on('/v1/workspaces', { body: [] });
  client.on('/v1/git', { body: { version: null, problem: 'Braid can’t find git.' } });
  await app.start();
  await vi.waitFor(() => expect(app.gitProblem).toBe('Braid can’t find git.'));
});

it('a git that’s too old is said until it’s updated', async () => {
  client.show();
  const why = 'Braid needs git 2.38 or later, and this machine has 2.34.1.';
  client.on('/v1/git', { body: { version: '2.34.1', problem: why } });
  await app.checkGit();
  expect(app.gitProblem).toBe(why);
  // braidd gone: what's known stays.
  client.on('/v1/git', { status: 500, body: { error: 'gone' } });
  await app.checkGit();
  expect(app.gitProblem).toBe(why);
  client.on('/v1/git', { body: { version: '2.51.0', problem: null } });
  await app.checkGit();
  expect(app.gitProblem).toBeNull();
});
