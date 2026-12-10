import { describe, expect, it } from 'vitest';
import type { Session, Worktree } from '../src/lib/types.ts';
import { lossFrom, sessionsIn, setupFailure, shortPath, slug, split, summary, tags } from '../src/lib/worktrees.ts';

function wt(over: Partial<Worktree> = {}): Worktree {
  return {
    id: '01J',
    repo: 'R',
    repo_name: 'web',
    name: 'fix-cart',
    path: '/acme/web.worktrees/fix-cart',
    branch: 'braid/fix-cart',
    base: 'main',
    parked: false,
    missing: false,
    locked: false,
    braid: true,
    setup: null,
    setup_code: null,
    setup_log: null,
    changed: 0,
    ahead: 0,
    behind: 0,
    created: 0,
    ...over,
  };
}

/** Only the fields `sessionsIn` reads. */
function session(id: string, cwd: string, over: Partial<Session> = {}): Session {
  return { id, cwd, state: 'working', last: 0, ...over } as Session;
}

describe('slug', () => {
  // The same cases as braid_ws::worktree::slug, so the form's preview is the
  // name braidd will make.
  it('makes the name braidd makes', () => {
    expect(slug('Fix cart')).toBe('fix-cart');
    expect(slug('  Fix   the  CART totals!! ')).toBe('fix-the-cart-totals');
    expect(slug('feat/login_flow')).toBe('feat-login-flow');
    expect(slug('Ünïcode name')).toBe('n-code-name');
    expect(slug('!!!')).toBeNull();
    expect(slug('')).toBeNull();
    expect(slug('a'.repeat(60))).toHaveLength(48);
    expect(slug(`${'a'.repeat(47)} b`)).toBe('a'.repeat(47));
  });
});

describe('worktree copy', () => {
  it('summarises changes and distance from the base', () => {
    expect(summary(wt())).toBe('No changes yet');
    expect(summary(wt({ changed: 3, ahead: 2, behind: 1 }))).toBe('3 changed · 2 ahead of main · 1 behind main');
    // Without a base there is nothing to be ahead of.
    expect(summary(wt({ base: null, ahead: null, behind: null, changed: 1 }))).toBe('1 changed');
  });

  it('badges state in words, most pressing first', () => {
    expect(tags(wt())).toEqual([]);
    expect(tags(wt({ missing: true, parked: true, locked: true })).map((t) => t.label)).toEqual([
      'Folder gone',
      'Locked',
      'Parked',
    ]);
    expect(tags(wt({ setup: 'running' }))).toEqual([{ label: 'Setting up', tone: 'accent' }]);
    expect(tags(wt({ setup: 'failed' }))).toEqual([{ label: 'Setup failed', tone: 'crit' }]);
    expect(tags(wt({ setup: 'ok' }))).toEqual([]);
  });

  it('says how setup failed', () => {
    expect(setupFailure(wt({ setup: 'failed', setup_code: 2 }))).toBe('Setup failed (exit 2).');
    expect(setupFailure(wt({ setup: 'failed' }))).toBe('Setup didn’t finish.');
  });

  it('shortens Braid’s own paths and leaves others to their name', () => {
    expect(shortPath(wt())).toBe('web.worktrees/fix-cart');
    expect(shortPath(wt({ name: 'probe', path: '/acme/web/.claude/worktrees/probe' }))).toBe('probe');
  });
});

describe('sessionsIn', () => {
  it('finds sessions inside the folder, not ones beside it, live first', () => {
    const w = wt();
    const list = [
      session('beside', '/acme/web.worktrees/fix-cart-2'),
      session('ended', '/acme/web.worktrees/fix-cart', { state: 'ended', last: 9 }),
      session('root', '/acme/web.worktrees/fix-cart', { last: 1 }),
      session('deep', '/acme/web.worktrees/fix-cart/src', { last: 5 }),
      session('main', '/acme/web'),
    ];
    expect(sessionsIn(w, list).map((s) => s.id)).toEqual(['deep', 'root', 'ended']);
  });
});

describe('split', () => {
  it('puts parked worktrees apart, each list by repo then name', () => {
    const { live, parked } = split([
      wt({ name: 'b', repo_name: 'web' }),
      wt({ name: 'z', repo_name: 'api' }),
      wt({ name: 'a', repo_name: 'web', parked: true }),
      wt({ name: 'a', repo_name: 'web' }),
    ]);
    expect(live.map((w) => `${w.repo_name}/${w.name}`)).toEqual(['api/z', 'web/a', 'web/b']);
    expect(parked.map((w) => w.name)).toEqual(['a']);
  });
});

describe('lossFrom', () => {
  it('reads what braidd said removal would lose', () => {
    expect(
      lossFrom({ error: 'fix-cart has 1 uncommitted change.', uncommitted: ['src/new.ts', 7], commits: 2 }, 'x'),
    ).toEqual({ message: 'fix-cart has 1 uncommitted change.', uncommitted: ['src/new.ts'], commits: 2 });
    expect(lossFrom({}, 'Request failed (409).')).toEqual({ message: 'Request failed (409).', uncommitted: [], commits: 0 });
  });
});
