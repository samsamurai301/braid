import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import CommitList from '../src/lib/repo/components/CommitList.svelte';
import RefPicker from '../src/lib/repo/components/RefPicker.svelte';
import { commitMenu } from '../src/lib/repo/menus.ts';
import { isShown, knownRefs, parseShown, pruneShown, refName, setShown, shownLabel, type Shown } from '../src/lib/repo/shown.ts';
import { defaultQuery, repo } from '../src/lib/repo/store.svelte.ts';
import type { Branch, Refs } from '../src/lib/repo/types.ts';

const branch = (name: string, current = false): Branch => ({
  name, sha: 'a'.repeat(40), current, upstream: null, ahead: 0, behind: 0, gone: false, subject: '', time: 0, worktree: null,
});
const remote = (name: string) => ({ name, full: `origin/${name}`, sha: 'b'.repeat(40), subject: '', time: 0, remote: 'origin' });
const refs: Refs = {
  head: null,
  default_branch: null,
  branches: [branch('main', true), branch('feat/x'), branch('v1')],
  remotes: [{ name: 'origin', url: '', branches: [remote('main'), remote('old')] }] as unknown as Refs['remotes'],
  tags: [{ name: 'v1', sha: 'c'.repeat(40) }] as unknown as Refs['tags'],
  stashes: [], worktrees: [], submodules: [],
};
const known = knownRefs(refs);
const all: Shown = { scope: 'all', refs: [], hide: [] };

describe('refs in the graph', () => {
  it('hides one ref, and a branch and a tag of one name apart', () => {
    const s = setShown(all, 'refs/heads/v1', false, known);
    expect(isShown(s, 'refs/heads/v1')).toBe(false);
    expect(isShown(s, 'refs/tags/v1')).toBe(true);
    expect(setShown(s, 'refs/heads/v1', true, known)).toEqual(all);
    expect(shownLabel(s)).toBe('All but 1');
  });

  it('hides a whole remote, and brings one of its branches back', () => {
    const one = setShown(all, 'refs/remotes/origin/old', false, known);
    const s = setShown(one, 'refs/remotes/origin/*', false, known);
    expect(s.hide).toEqual(['refs/remotes/origin/*']);
    expect(isShown(s, 'refs/remotes/origin/main')).toBe(false);
    expect(refName('refs/remotes/origin/*')).toBe('everything on origin');
    const back = setShown(s, 'refs/remotes/origin/main', true, known);
    expect(back.hide).toEqual(['refs/remotes/origin/old']);
  });

  it('picks several refs, starting from the current branch', () => {
    const head: Shown = { scope: 'head', refs: [], hide: [] };
    const s = setShown(head, 'refs/heads/feat/x', true, known);
    expect(s).toEqual({ scope: 'refs', refs: ['refs/heads/main', 'refs/heads/feat/x'], hide: [] });
    expect(shownLabel(s)).toBe('2 branches');
    const one = setShown(s, 'refs/heads/main', false, known);
    expect(shownLabel(one)).toBe('feat/x');
    expect(setShown(one, 'refs/heads/feat/x', false, known).scope).toBe('head');
  });

  it('remembers the choice, and drops refs that are gone', () => {
    const s: Shown = { scope: 'refs', refs: ['refs/heads/feat/x', 'refs/heads/gone'], hide: ['refs/remotes/origin/*', 'refs/remotes/fork/*'] };
    expect(parseShown(JSON.stringify(s))).toEqual(s);
    expect(pruneShown(s, refs)).toEqual({ scope: 'refs', refs: ['refs/heads/feat/x'], hide: ['refs/remotes/origin/*'] });
    expect(pruneShown({ ...s, refs: ['refs/heads/gone'] }, refs).scope).toBe('all');
    expect(pruneShown(all, refs)).toBe(all);
    expect(parseShown('{"scope":"refs","refs":[1,"--all"]}')).toEqual(all);
    expect(parseShown(null)).toEqual(all);
  });

  it('treats the stashes as one thing to hide, even while there are none', () => {
    const s = setShown(all, 'refs/stash', false, known);
    expect(shownLabel(s)).toBe('All but 1');
    expect(refName('refs/stash')).toBe('stashes');
    expect(pruneShown(s, refs)).toBe(s);
    expect(knownRefs(refs).some((k) => k.kind === 'stash')).toBe(false);
  });

  it('gives a stash in the graph its own actions and changes', () => {
    const sha = 'd'.repeat(40);
    repo.refs = { ...refs, stashes: [{ index: 1, sha, message: 'On main: idea', time: 0 }] };
    const labels = commitMenu({ sha, parents: ['a'.repeat(40)], author: '', email: '', time: 0, subject: 'On main: idea', refs: [], ai: false }).map((i) => ('label' in i ? i.label : ''));
    expect(labels).toContain('Pop (apply and drop)');
    expect(labels.some((l) => l.startsWith('Cherry-pick'))).toBe(false);
    expect(repo.stashAt(sha)).toBe(1);
    expect(repo.stashAt('a'.repeat(40))).toBeNull();
    repo.refs = null;
  });

  it('lists every ref to tick, and names the hidden ones over the list', () => {
    repo.refs = refs;
    repo.query = { ...defaultQuery(), hide: ['refs/remotes/origin/old'] };
    const picker = render(RefPicker).body;
    const box = (name: string): string => {
      const end = picker.search(new RegExp(`<span[^>]*>${name}</span>`));
      return picker.slice(picker.lastIndexOf('<input', end), end);
    };
    expect(box('origin/old')).not.toContain('checked');
    expect(box('feat/x')).toContain('checked');
    expect(box('main')).toContain('disabled');
    const list = render(CommitList).body;
    expect(list).toContain('aria-label="Branches hidden"');
    expect(list).toContain('aria-label="Show origin/old"');
    repo.query = { ...defaultQuery(), scope: 'refs', refs: ['refs/heads/feat/x', 'refs/tags/v1'] };
    const picked = render(CommitList).body;
    expect(picked).toContain('aria-label="Branches picked"');
    expect(picked).toContain('aria-label="Stop showing feat/x"');
    repo.query = defaultQuery();
    repo.refs = null;
  });
});
