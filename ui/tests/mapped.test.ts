import { render } from 'svelte/server';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { app } from '../src/lib/app.svelte.ts';
import Legend from '../src/lib/components/Legend.svelte';
import MappedBar from '../src/lib/components/MappedBar.svelte';
import { describe as say, facts } from '../src/lib/format.ts';
import { changedIn, live, loadMapped, stepOf, type MapRequest } from '../src/lib/map/mapped.ts';
import type { Palette, RGBA } from '../src/lib/map/palette.ts';
import { STRIDE } from '../src/lib/map/renderer.ts';
import { buildScene } from '../src/lib/map/scene.ts';
import { paletteActions } from '../src/lib/palette.ts';
import { RepoApi } from '../src/lib/repo/api.ts';
import CommitDetails from '../src/lib/repo/components/CommitDetails.svelte';
import { branchMenu, commitMenu, remoteBranchMenu, stashMenu } from '../src/lib/repo/menus.ts';
import { showOnMap } from '../src/lib/repo/onmap.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';
import type { RepoState } from '../src/lib/repo/types.ts';
import type { MapNode } from '../src/lib/types.ts';

const c = (v: number): RGBA => [v, v, v, 1];
const palette: Palette = {
  surface: c(0), sunken: c(0), raised: c(1), regionA: c(0.9), regionB: c(0.8), line: c(0.5), lineStrong: c(0.4),
  accent: c(0.3), warn: c(0.2), crit: c(0.25), ink: c(0), lens: [c(0.1), c(0.2), c(0.3), c(0.4), c(0.5)],
  human: c(0), ai: c(0), mixed: c(0), unknown: c(0),
};
const node = (id: string, kind: MapNode['kind'], parent: string | null, changes: number, x: number): MapNode => ({
  id, kind, parent, name: id, path: id, lines: 100, files: 1, changes, binary: false, kids: 0, rect: [x, 0, 10, 10], ai: 0, mixed: 0, human: 0,
});
const sha = (s: string): string => s.repeat(40);
const labels = (items: ReturnType<typeof branchMenu>): string[] => items.flatMap((i) => ('label' in i && !i.disabled ? [i.label] : []));

let asked: string[] = [];
let answer: object = {};

beforeEach(() => {
  asked = [];
  answer = { nodes: [['ws', 40, 2], ['web', 40, 2], ['cart.ts', 40, 1], ['logo.png', 0, 1]], lines: 40, files: 2, gone: [], gone_count: 0, against: null };
  vi.stubGlobal('fetch', (url: string) => {
    asked.push(url);
    return Promise.resolve(new Response(JSON.stringify(answer), { headers: { 'content-type': 'application/json' } }));
  });
  vi.stubGlobal('document', { querySelector: () => null });
  app.graph.apply({
    t: 'snapshot', version: 1, root: 'ws', world: [40, 10],
    nodes: [node('ws', 'workspace', null, 7, 0), node('web', 'repo', 'ws', 7, 0), node('cart.ts', 'file', 'web', 0, 0), node('logo.png', 'file', 'web', 0, 10), node('old.ts', 'file', 'web', 7, 20)],
  } as never);
  repo.api = new RepoApi('W', 'web');
  repo.state = { head: { branch: 'main', sha: sha('b'), detached: false, unborn: false }, op: null, default_branch: 'main' } as unknown as RepoState;
  app.view = 'repo';
  app.lens = 'ai';
});

afterEach(() => {
  vi.unstubAllGlobals();
  repo.api = null;
  repo.state = null;
  repo.refs = null;
  repo.problem = null;
  app.mapped = null;
  app.lens = 'changes';
  app.view = 'map';
});

describe('a commit on the map', () => {
  const colours = () => {
    const { data, count } = buildScene({ graph: app.graph, palette, lens: app.lens, selected: null, hovered: null, origin: [0, 0], mapped: app.shownChange });
    return Array.from({ length: count }, (_, i) => ({ rect: [...data.slice(i * STRIDE, i * STRIDE + 4)], fill: +(data[i * STRIDE + 4] ?? 0).toFixed(1) }));
  };

  it('colours the map by the lines it changed, and never moves it', async () => {
    app.lens = 'changes';
    const before = colours();
    const reveal = vi.fn();
    app.controls = { reveal } as never;
    await showOnMap({ from: 'commit', sha: sha('c'), parent: 2 }, 'commit ccccccc', 'Fix the total');
    expect(asked).toEqual([`/v1/repos/W/web/map?from=commit&sha=${sha('c')}&parent=2`]);
    expect([app.view, app.lens]).toEqual(['map', 'changes']);
    expect(reveal).toHaveBeenCalledWith('web');
    const after = colours();
    expect(after.map((x) => x.rect)).toEqual(before.map((x) => x.rect));
    const at = (all: typeof after, x: number): number | undefined => all.slice(2).find((i) => i.rect[0] === x)?.fill;
    // cart.ts takes its 40 lines, the image the lightest step, and the
    // file changed in the last 24 hours nothing.
    expect(at(before, 20)).toBe(0.2);
    expect(at(after, 20)).toBe(0.8);
    expect(at(after, 0)).toBe(palette.lens[stepOf({ lines: 40, files: 1 }) - 1]?.[0]);
    expect(at(after, 10)).toBe(0.1);
    app.controls = null;
  });

  it('says so in a bar, the legend, the facts and to screen readers, with a way back', async () => {
    answer = { ...answer, gone: ['src/dead.ts'], gone_count: 1 };
    await showOnMap({ from: 'commit', sha: sha('c') }, 'commit ccccccc', 'Fix the total');
    const shown = app.shownChange;
    if (!shown) throw new Error('nothing shown');
    const bar = render(MappedBar, { props: { shown } }).body.replace(/<!--.*?-->/g, '').replace(/\s+/g, ' ');
    expect(bar).toContain('Showing <strong');
    for (const words of ['commit ccccccc', 'Fix the total', '2 files, 40 lines changed', '1 not on the map now', 'Back to the last 24 h', 'Repository']) expect(bar).toContain(words);
    expect(bar).toContain('title="src/dead.ts"');
    expect(render(Legend).body).toContain('lines changed in commit ccccccc');
    const cart = app.graph.get('cart.ts') as MapNode;
    const old = app.graph.get('old.ts') as MapNode;
    expect(facts(cart, shown)).toContain('40 lines changed in commit ccccccc');
    expect(facts(app.graph.get('logo.png') as MapNode, shown)).toContain('changed in commit ccccccc, no lines counted');
    expect(say(app.graph, old, shown)).toContain('no change in commit ccccccc');
    // Another lens doesn't show it, and the palette goes back too.
    app.lens = 'ai';
    expect(app.shownChange).toBeNull();
    const back = paletteActions().find((i) => i.id === 'a:24h');
    expect(back?.detail).toBe('Shows commit ccccccc now');
    back?.run();
    expect([app.mapped, app.lens]).toEqual([null, 'changes']);
    expect(facts(old, app.shownChange)).toContain('7 lines changed in 24 h');
    expect(changedIn(old, null).lines).toBe(7);
  });

  it('stays where it is when a branch has nothing of its own, or braidd refuses', async () => {
    const say = vi.spyOn(repo, 'say').mockImplementation(() => {});
    answer = { nodes: [], lines: 0, files: 0, gone: [], gone_count: 0, against: 'main' };
    await showOnMap({ from: 'branch', sha: 'refs/heads/done' }, 'done', '');
    expect(say).toHaveBeenCalledWith('done has no change that isn’t in main already.');
    expect([app.view, app.mapped]).toEqual(['repo', null]);
    vi.stubGlobal('fetch', () => Promise.resolve(new Response(JSON.stringify({ error: 'gone' }), { status: 422 })));
    await showOnMap({ from: 'commit', sha: 'x' }, 'commit x', '');
    expect(repo.problem).not.toBeNull();
    expect([app.view, app.mapped]).toEqual(['repo', null]);
    say.mockRestore();
  });

  it('opens from the menu of a commit, a branch, a remote branch and a stash', () => {
    const b = { name: 'x', sha: sha('c'), current: false, upstream: null, ahead: 0, behind: 0, gone: false, subject: '', time: 0, worktree: null };
    expect(labels(branchMenu(b))).toContain('Show x on the map');
    // The default branch is what the others are measured from.
    expect(labels(branchMenu({ ...b, name: 'main' }))).not.toContain('Show main on the map');
    repo.refs = { head: 'x', default_branch: 'develop', branches: [b, { ...b, name: 'main' }, { ...b, name: 'develop' }], remotes: [], tags: [], stashes: [], worktrees: [], submodules: [] };
    expect(repo.defaultBranch).toBe('develop');
    expect(labels(branchMenu({ ...b, name: 'main' }))).toContain('Show main on the map');
    expect(labels(branchMenu({ ...b, name: 'develop' }))).not.toContain('Show develop on the map');
    const rb: object = { name: 'x', full: 'origin/x', remote: 'origin', sha: sha('c'), subject: '', time: 0 };
    expect(labels(remoteBranchMenu(rb as never))).toContain('Show origin/x on the map');
    expect(labels(commitMenu({ sha: sha('c'), parents: [], author: '', email: '', time: 0, subject: '', refs: [], ai: false }))).toContain('Show on the map');
    expect(labels(stashMenu({ index: 0, sha: sha('d'), message: 'wip', branch: 'main', time: 0 } as never))).toContain('Show on the map');
    expect(render(CommitDetails, { props: { sha: sha('c') } }).body).toContain('Loading ccccccc');
  });

  it('reads files on disk again as they change, and a commit once', async () => {
    const of = (from: MapRequest['of']['from']): MapRequest => ({ ws: 'W', repo: 'web', wt: '/wt/a b', of: { from, base: 'v1' }, name: '', detail: '' });
    expect(live(await loadMapped(of('tree')))).toBe(true);
    expect(live(await loadMapped(of('range')))).toBe(false);
    expect(asked[0]).toBe('/v1/repos/W/web/map?from=tree&base=v1&wt=%2Fwt%2Fa+b');
  });
});
