import { describe, expect, it } from 'vitest';
import { actionForKey, changed, foreseen, initialRows, move, planBody, preview, problems, setAction, setMessage, steps, worthwhile } from '../src/lib/repo/rebase.ts';
import type { LogCommit } from '../src/lib/repo/types.ts';

const c = (sha: string, subject: string): LogCommit => ({
  sha,
  parents: [],
  author: 'A',
  email: 'a@x',
  time: 0,
  subject,
  refs: [],
  ai: false,
});

const plan = { onto: 'o', moves: false, commits: [c('a1', 'Add cart'), c('b2', 'Fix typo'), c('c3', 'Add tests')] };

describe('rebase plans', () => {
  const rows = initialRows(plan);

  it('starts by picking every commit as it is', () => {
    expect(rows.map((r) => r.action)).toEqual(['pick', 'pick', 'pick']);
    expect(changed(rows, rows)).toBe(false);
  });

  it('asks for the commit it lands on, or the first commit when there is none', () => {
    const steps = [{ sha: 'a1', action: 'pick' }, { sha: 'b2', action: 'pick' }, { sha: 'c3', action: 'pick' }];
    expect(planBody('o', rows, true, true)).toEqual({ onto: 'o', steps, autostash: true, update_refs: false });
    expect(planBody(null, rows, false, false)).toEqual({ root: true, steps, autostash: false, update_refs: false });
  });

  it('is foreseen in its own order, without the dropped commits', () => {
    const plan = setAction(setAction(move(rows, 2, 0), 1, 'drop'), 2, 'fixup');
    expect(foreseen('o', plan)).toEqual({ op: 'rebase', rev: 'o', revs: ['c3', 'b2'] });
  });

  it('is worth running as it is when the base moved', () => {
    expect(worthwhile(rows, rows, false)).toBe(false);
    expect(worthwhile(rows, rows, true)).toBe(true);
    expect(worthwhile(setAction(rows, 1, 'drop'), rows, false)).toBe(true);
    expect(worthwhile([], [], true)).toBe(false);
  });

  it('reorders and notices the change', () => {
    const moved = move(rows, 2, 0);
    expect(moved.map((r) => r.sha)).toEqual(['c3', 'a1', 'b2']);
    expect(changed(moved, rows)).toBe(true);
    expect(move(rows, 0, 0)).toBe(rows);
  });

  it('folds squash and fixup into the commit before', () => {
    const p = setAction(setAction(rows, 1, 'fixup'), 2, 'squash');
    const out = preview(p);
    expect(out).toHaveLength(1);
    expect(out[0]?.from).toEqual(['a1', 'b2', 'c3']);
    expect(out[0]?.subject).toBe('Add cart');
  });

  it('leaves dropped commits out and shows new messages', () => {
    let p = setAction(rows, 1, 'drop');
    p = setAction(p, 0, 'reword');
    p = setMessage(p, 0, 'Add the cart\n\nWith totals.');
    const out = preview(p);
    expect(out.map((r) => r.subject)).toEqual(['Add the cart', 'Add tests']);
    expect(steps(p)).toEqual([
      { sha: 'a1', action: 'reword', message: 'Add the cart\n\nWith totals.' },
      { sha: 'b2', action: 'drop' },
      { sha: 'c3', action: 'pick' },
    ]);
  });

  it('refuses a squash with nothing before it, and dropping everything', () => {
    expect(problems(setAction(rows, 0, 'squash'))[0]).toMatch(/needs a commit before it/);
    const allDropped = rows.reduce((p, _, i) => setAction(p, i, 'drop'), rows);
    expect(problems(allDropped)[0]).toMatch(/Every commit is dropped/);
    expect(problems(rows)).toEqual([]);
  });

  it('drops a message when the action no longer takes one', () => {
    const p = setAction(setMessage(setAction(rows, 0, 'reword'), 0, 'x'), 0, 'pick');
    expect(p[0]?.message).toBeNull();
  });

  it('maps action letters', () => {
    expect(actionForKey('s')).toBe('squash');
    expect(actionForKey('F')).toBe('fixup');
    expect(actionForKey('z')).toBeNull();
  });
});
