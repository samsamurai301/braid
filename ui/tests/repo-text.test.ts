import { describe, expect, it } from 'vitest';
import { diffParams, logParams, query } from '../src/lib/repo/api.ts';
import { listMove, repoKey, Sequence } from '../src/lib/repo/keys.ts';
import {
  badRefName,
  monogram,
  opSentence,
  pushLabel,
  refName,
  refWords,
  renamedFrom,
  signatureWords,
  staged,
  statusLetter,
  unstaged,
} from '../src/lib/repo/text.ts';
import { joinMessage, splitMessage } from '../src/lib/repo/message.ts';
import type { FileStatus, RepoState, Signature } from '../src/lib/repo/types.ts';

function state(over: Partial<RepoState> = {}): RepoState {
  return {
    root: '/w/web',
    head: { branch: 'main', sha: 'abcdef1234', detached: false, unborn: false },
    upstream: null,
    op: null,
    counts: { staged: 0, unstaged: 0, untracked: 0, conflicted: 0 },
    stashes: 0,
    ...over,
  };
}

const fs = (path: string, index: FileStatus['index'], work: FileStatus['work'], conflict: string | null = null): FileStatus => ({
  path,
  orig: null,
  index,
  work,
  conflict,
  submodule: false,
});

describe('words', () => {
  it('puts numbers and places in push labels', () => {
    expect(pushLabel(3, 'origin/main')).toBe('Push 3 commits to origin/main');
    expect(pushLabel(1, 'origin/main')).toBe('Push 1 commit to origin/main');
    expect(pushLabel(0, null)).toBe('Push');
  });

  it('names branches in the operation banner, never ours and theirs', () => {
    const merging = state({
      op: { kind: 'merge', step: null, total: null, head_name: null, onto: 'f00', label: 'feat/cart', message: null },
      counts: { staged: 0, unstaged: 0, untracked: 0, conflicted: 2 },
    });
    expect(opSentence(merging)).toBe('Merging feat/cart into main: 2 files have conflicts.');
    const rebasing = state({
      op: { kind: 'rebase', step: 3, total: 7, head_name: 'feat/x', onto: 'abc1234', label: 'main', message: null },
    });
    expect(opSentence(rebasing)).toBe('Rebasing feat/x onto main, step 3 of 7.');
    const root = state({
      op: { kind: 'rebase', step: 1, total: 7, head_name: 'main', onto: null, label: null, message: null },
    });
    expect(opSentence(root)).toBe('Rebasing main from the first commit, step 1 of 7.');
    expect(opSentence(state())).toBe('');
  });

  it('says what a bisect found, or why it can’t tell', () => {
    const bisect = { kind: 'bisect', step: null, total: null, head_name: 'main', onto: null, label: null, message: null } as const;
    const at = { branch: null, sha: 'f'.repeat(40), detached: true, unborn: false };
    expect(opSentence(state({ head: at, op: bisect }))).toBe('Bisecting: mark fffffff good or bad to narrow it down.');
    // Marked already: the other mark is for another commit.
    expect(opSentence(state({ head: at, op: { ...bisect, waits_for: 'good' } }))).toBe('Bisecting: fffffff is marked bad. Now mark an older commit that still worked as good, from its menu in the list.');
    expect(opSentence(state({ head: at, op: { ...bisect, waits_for: 'bad' } }))).toContain('fffffff is marked good. Now mark a later commit');
    expect(opSentence(state({ head: at, op: { ...bisect, onto: 'a'.repeat(40), message: 'Fix cart' } }))).toBe('Bisect found it: aaaaaaa “Fix cart” is where it changed.');
    expect(opSentence(state({ head: at, op: { ...bisect, total: 2 } }))).toContain('it changed in one of 2.');
    const words = (['bisect-good', 'bisect-bad', 'bisect-skip'] as const).map((kind) => refWords({ kind, name: kind.slice(7), current: false }));
    expect(words).toEqual(['marked good in the bisect', 'marked bad in the bisect', 'marked skip in the bisect']);
  });

  it('says what a signature is worth, and nothing when there is none', () => {
    const s = (status: Signature['status'], signer: string | null = null) => signatureWords({ status, signer, key: null });
    expect(s('good', 'ada@x')).toEqual({ tone: 'ok', text: 'Signed by ada@x' });
    expect(s('bad')).toEqual({ tone: 'crit', text: 'Bad signature' });
    expect(s('error')).toEqual({ tone: 'warn', text: 'Signature can’t be checked' });
    expect(s('none')).toBeNull();
  });

  it('checks branch names before braidd does', () => {
    expect(badRefName('feat/cart')).toBeNull();
    expect(badRefName('')).toBe('Name it.');
    expect(badRefName('a b')).toMatch(/spaces/);
    expect(badRefName('-x')).toMatch(/dash/);
    expect(badRefName('a..b')).toMatch(/doesn’t allow/);
    expect(badRefName('a.lock')).toMatch(/doesn’t allow/);
    expect(refName('  fix the cart ')).toBe('fix-the-cart');
  });

  it('splits files into unstaged and staged', () => {
    const files = [fs('a', 'M', '.'), fs('b', '.', 'M'), fs('c', 'M', 'M'), fs('d', '?', '?'), fs('e', 'U', 'U', 'UU')];
    expect(unstaged(files).map((f) => f.path)).toEqual(['b', 'c', 'd']);
    expect(staged(files).map((f) => f.path)).toEqual(['a', 'c']);
    expect(statusLetter('?')).toBe('N');
  });

  it('names where a renamed file was, on the side that renamed it', () => {
    const moved = { ...fs('b', 'R', 'M'), orig: 'a' };
    expect(renamedFrom([moved], 'b', 'index')).toBe('a');
    expect(renamedFrom([moved], 'b', 'work')).toBeNull();
    expect(renamedFrom([fs('b', 'M', '.')], 'b', 'index')).toBeNull();
    expect(query(diffParams({ from: 'index', path: 'b', orig: 'a' }))).toBe('?from=index&path=b&orig=a');
  });

  it('joins and splits commit messages', () => {
    expect(joinMessage(' Subject ', '')).toBe('Subject');
    expect(joinMessage('Subject', 'Body\n')).toBe('Subject\n\nBody');
    expect(splitMessage('Subject\n\nBody\nmore')).toEqual({ subject: 'Subject', body: 'Body\nmore' });
  });

  it('makes monograms, no pictures', () => {
    expect(monogram('Ana Lima')).toBe('AL');
    expect(monogram('sam')).toBe('SA');
    expect(monogram('')).toBe('?');
  });
});

describe('query strings', () => {
  it('leaves out empty and false values', () => {
    expect(query({ a: 1, b: '', c: false, d: null, e: true })).toBe('?a=1&e=1');
    expect(query({})).toBe('');
  });

  it('sends the log query braidd reads', () => {
    const p = logParams({
      limit: 500,
      order: 'topo',
      scope: 'refs',
      refs: ['refs/heads/main', 'refs/heads/feat/x,2'],
      hide: ['refs/tags/v1'],
      first_parent: false,
      reflog: true,
      at: '',
      q: ' fix ',
      author: '',
      path: '',
      content: '',
    });
    expect(query(p)).toBe('?limit=500&order=topo&scope=refs&refs=refs%2Fheads%2Fmain+refs%2Fheads%2Ffeat%2Fx%2C2&reflog=1&q=fix');
  });

  it('leaves whitespace out when it is shown as is', () => {
    expect(query(diffParams({ from: 'work', path: 'a b.ts', ws: 'none', context: 3 }))).toBe('?from=work&path=a+b.ts&context=3');
    expect(query(diffParams({ from: 'commit', sha: 'abc', ws: 'all', full: true }))).toBe('?from=commit&sha=abc&ws=all&full=1');
  });
});

describe('keys', () => {
  it('completes two-key sequences in time only', () => {
    const s = new Sequence(['g'], 1000);
    expect(s.feed('g', 0)).toBe('pending');
    expect(s.feed('r', 500)).toBe('g r');
    expect(s.feed('g', 1000)).toBe('pending');
    expect(s.feed('r', 3000)).toBeNull();
    expect(s.feed('x', 3100)).toBeNull();
  });

  it('says when the next key belongs to a sequence', () => {
    const s = new Sequence(['g'], 1000);
    expect(s.waiting(0)).toBe(false);
    s.feed('g', 0);
    expect(s.waiting(500)).toBe(true);
    expect(s.waiting(1500)).toBe(false);
    s.feed('m', 600);
    expect(s.waiting(650)).toBe(false);
  });

  it('maps single keys and leaves modified ones alone', () => {
    const k = (key: string, mods: Partial<KeyboardEvent> = {}) =>
      repoKey({ key, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...mods });
    expect(k('p')).toBe('push');
    expect(k('N')).toBe('prev-hunk');
    expect(k('z', { metaKey: true })).toBe('undo');
    expect(k('p', { ctrlKey: true })).toBeNull();
    expect(k('q')).toBeNull();
  });

  it('moves list cursors and stays in range', () => {
    expect(listMove('ArrowDown', 0, 3)).toBe(1);
    expect(listMove('j', 2, 3)).toBe(2);
    expect(listMove('k', 0, 3)).toBe(0);
    expect(listMove('End', 0, 3)).toBe(2);
    expect(listMove('PageDown', 0, 30, 10)).toBe(10);
    expect(listMove('x', 0, 3)).toBeNull();
    expect(listMove('ArrowDown', 0, 0)).toBeNull();
  });
});
