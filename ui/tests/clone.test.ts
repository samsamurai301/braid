// Cloning: from a URL or from the person's repos on GitHub and GitLab, and
// what is said about where the clone ends up.
import { beforeEach, describe, expect, it } from 'vitest';
import { actionList } from '../src/lib/repo/actions.ts';
import { invalid, matching, type Choices } from '../src/lib/repo/dialogs.ts';
import { addRepoMenu } from '../src/lib/repo/menus.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';
import { runningCount } from '../src/lib/repo/text.ts';
import type { Forge } from '../src/lib/repo/types.ts';
import { app } from '../src/lib/app.svelte.ts';
import { client } from './support/client.ts';

const cloned = (path: string, added: boolean) => ({ body: { ok: true, activity: 'a1', path, added } });
const options = (): Promise<Choices> => {
  const f = client.field('url');
  if (f?.kind !== 'choose') throw new Error('Nothing to choose from.');
  return f.load();
};

beforeEach(() => {
  client.show();
  app.workspaces = [{ id: 'ws', name: 'W', root: '/w', repos: [] }] as unknown as typeof app.workspaces;
  client.on('/v1/workspaces', { body: app.workspaces });
});

describe('cloning by URL', () => {
  it('is offered by the button after the tabs, and by the palette', () => {
    expect(client.labels(addRepoMenu())).toEqual(['Clone a repo by its URL…', 'Clone from GitHub…', 'Clone from GitLab…', 'Create a repository…']);
    const ids = actionList().map((a) => a.id);
    expect(ids).toEqual(expect.arrayContaining(['g:clone', 'g:clone-gh', 'g:clone-glab']));
  });

  it('says the clone joins the workspace only when it does', async () => {
    client.pick(addRepoMenu(), 'Clone a repo by its URL…');
    expect(client.words()).toContain('It joins this workspace');
    expect(client.words({ into: '/w/libs/' })).toContain('It joins this workspace');
    expect(client.words({ into: '/work' })).toContain('outside this workspace’s folder');
    expect(client.words({ into: '~/code' })).toBe('');
    client.on('/v1/clone', cloned('/w/shop', true));
    await client.submit({ url: ' https://example.com/ada/shop.git ' });
    expect(client.sent).toEqual([{ path: '/v1/clone', body: { url: 'https://example.com/ada/shop.git', into: '/w', ws: 'ws' } }]);
    expect(repo.notice).toBe('Cloned. shop is in the repo tabs now.');
  });

  it('says where the clone is when it isn’t in the workspace', async () => {
    client.pick(addRepoMenu(), 'Clone a repo by its URL…');
    client.on('/v1/clone', cloned('/away/shop', false));
    await client.submit({ url: 'x', into: '/away' });
    expect(repo.notice).toBe('Cloned to /away/shop. It isn’t in this workspace, so it has no tab here.');
  });
});

describe('cloning from a forge', () => {
  const shop = { name: 'ada/shop', about: 'Where things are sold', private: true, fork: true, archived: false };
  const old = { name: 'acme/old', about: null, private: false, fork: false, archived: true };

  it('lists the person’s repos and clones the picked one', async () => {
    client.pick(addRepoMenu(), 'Clone from GitHub…');
    expect(client.asked).toEqual([]);
    client.on('/v1/forge/repos', { body: { repos: [shop, old], more: false } });
    expect(await options()).toEqual({
      options: [
        { value: 'ada/shop', label: 'ada/shop', about: 'Where things are sold', marks: ['private', 'fork'] },
        { value: 'acme/old', label: 'acme/old', about: null, marks: ['archived'] },
      ],
      note: '2 repos, the latest changes first.',
    });
    expect(client.asked).toEqual(['/v1/forge/repos?cli=gh']);
    expect(invalid(client.dialog.fields, client.values())).toBe('Pick a repo to clone.');
    expect(client.button({ url: 'ada/shop' })).toBe('Clone ada/shop');
    client.on('/v1/clone', cloned('/w/shop', true));
    await client.submit({ url: 'ada/shop' });
    expect(client.sent).toEqual([{ path: '/v1/clone', body: { url: 'ada/shop', into: '/w', ws: 'ws', via: 'gh' } }]);
  });

  it('goes to the forge the open repo is on, when it’s one of their own', async () => {
    repo.forge = { kind: 'gitlab', host: 'git.example.com', cli: 'glab' } as Forge;
    client.pick(addRepoMenu(), 'Clone from git.example.com…');
    client.on('/v1/forge/repos', { body: { repos: Array.from({ length: 500 }, () => shop), more: true } });
    expect((await options()).note).toBe('The 500 with the latest changes. Clone any other by its URL.');
    expect(client.asked).toEqual(['/v1/forge/repos?cli=glab&host=git.example.com']);
    client.on('/v1/clone', cloned('/w/shop', true));
    await client.submit({ url: 'ada/shop' });
    expect(client.sent[0]?.body).toMatchObject({ via: 'glab', host: 'git.example.com' });
    expect(client.labels(addRepoMenu())).toContain('Clone from GitHub…');
  });

  it('passes on why there’s no list', async () => {
    client.pick(addRepoMenu(), 'Clone from GitHub…');
    client.on('/v1/forge/repos', { status: 422, body: { error: 'Install the GitHub CLI (gh), then run `gh auth login`.' } });
    await expect(options()).rejects.toThrow('Install the GitHub CLI');
  });

  it('narrows the list by every word, in the name or what it’s about', () => {
    const all = [shop, old].map((r) => ({ value: r.name, label: r.name, about: r.about }));
    expect(matching(all, 'SOLD ada').map((o) => o.value)).toEqual(['ada/shop']);
    expect(matching(all, ' ')).toHaveLength(2);
    expect(matching(all, 'nope')).toEqual([]);
  });
});

it('counts what runs for the whole workspace, clones too, with this repo’s own', () => {
  const list = [
    { state: 'running', repo: '' },
    { state: 'running', repo: 'web' },
    { state: 'running', repo: 'api' },
    { state: 'ok', repo: 'web' },
  ];
  expect(runningCount(list, 'web')).toBe(2);
});
