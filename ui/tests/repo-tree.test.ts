import { describe, expect, it } from 'vitest';
import { basename, fileTree, flattenFiles, parentOf, sidebar, visible } from '../src/lib/repo/tree.ts';
import type { Branch, Refs } from '../src/lib/repo/types.ts';

function branch(name: string, over: Partial<Branch> = {}): Branch {
  return { name, sha: 's', current: false, upstream: null, ahead: 0, behind: 0, gone: false, worktree: null, subject: '', time: 0, ...over };
}

const refs: Refs = {
  head: 'main',
  default_branch: 'main',
  branches: [branch('main', { current: true }), branch('feat/cart'), branch('feat/login'), branch('fix')],
  remotes: [
    {
      name: 'origin',
      fetch_url: 'git@x:a/b.git',
      push_url: 'git@x:a/b.git',
      branches: [{ remote: 'origin', name: 'main', full: 'origin/main', sha: 's', time: 0 }],
    },
  ],
  tags: [
    { name: 'v1.10.0', sha: 's', annotated: true, message: null, time: 0 },
    { name: 'v1.9.0', sha: 's', annotated: true, message: null, time: 0 },
  ],
  stashes: [],
  worktrees: [{ path: '/w/web', branch: 'main', sha: 's', main: true, current: true, locked: false, prunable: false }],
  submodules: [],
};

describe('sidebar', () => {
  const nodes = sidebar({ refs, changes: 3, filter: '' });

  it('starts with local changes and all commits, then sections that have something', () => {
    expect(nodes.map((n) => n.id)).toEqual(['changes', 'history', 'sec:branches', 'sec:remotes', 'sec:tags']);
    expect(nodes[0]?.count).toBe(3);
  });

  it('puts branches in folders by slash, folders first', () => {
    const branches = nodes.find((n) => n.id === 'sec:branches');
    expect(branches?.children.map((n) => n.label)).toEqual(['feat', 'fix', 'main']);
    const feat = branches?.children[0];
    expect(feat?.kind).toBe('folder');
    expect(feat?.children.map((n) => n.label)).toEqual(['cart', 'login']);
    expect(feat?.children[0]?.id).toBe('b:feat/cart');
    expect(feat?.children[0]?.level).toBe(3);
  });

  it('filters to matching refs and the sections that hold them', () => {
    const f = sidebar({ refs, changes: 0, filter: 'cart' });
    const ids = visible(f, new Set(), true).map((n) => n.id);
    expect(ids).toContain('b:feat/cart');
    expect(ids).not.toContain('b:feat/login');
    expect(ids).not.toContain('sec:tags');
  });
});

describe('visible and parentOf', () => {
  const nodes = sidebar({ refs, changes: 0, filter: '' });
  it('shows children of open nodes only', () => {
    const closed = visible(nodes, new Set());
    expect(closed.some((n) => n.id === 'b:main')).toBe(false);
    const open = visible(nodes, new Set(['sec:branches']));
    expect(open.some((n) => n.id === 'b:main')).toBe(true);
    expect(open.some((n) => n.id === 'b:feat/cart')).toBe(false);
  });

  it('finds a row’s parent for ArrowLeft', () => {
    const rows = visible(nodes, new Set(['sec:branches', 'b:feat/']));
    const i = rows.findIndex((n) => n.id === 'b:feat/cart');
    expect(rows[parentOf(rows, i)]?.id).toBe('b:feat/');
    expect(parentOf(rows, 0)).toBe(-1);
  });
});

describe('tags', () => {
  it('keep braidd’s order: by version, a pre-release under its release', () => {
    const tag = (name: string) => ({ name, sha: 'f00', annotated: false, message: null, time: 0 });
    const names = ['v10', 'v2', 'v1.0.0', 'v1.0.0-rc1'];
    const tree = sidebar({ refs: { ...refs, tags: names.map(tag) }, changes: 0, filter: '' });
    expect(visible(tree, new Set(['sec:tags'])).filter((n) => n.kind === 'tag').map((n) => n.label)).toEqual(names);
  });
});

describe('fileTree', () => {
  it('nests files in folders and joins single-folder chains', () => {
    const tree = fileTree(['src/lib/a.ts', 'src/lib/b.ts', 'README.md'], (p) => p);
    expect(tree.map((n) => n.name)).toEqual(['src/lib', 'README.md']);
    expect(tree[0]?.children.map((n) => n.name)).toEqual(['a.ts', 'b.ts']);
    expect(flattenFiles(tree).filter((n) => n.file).map((n) => n.file)).toEqual(['src/lib/a.ts', 'src/lib/b.ts', 'README.md']);
  });

  it('names a path’s last part', () => {
    expect(basename('/w/web.worktrees/cart/')).toBe('cart');
    expect(basename('web')).toBe('web');
  });
});
