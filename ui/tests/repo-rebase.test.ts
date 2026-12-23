import { describe, expect, it } from 'vitest';
import {
  acted,
  actionForKey,
  changed,
  dropAt,
  foreseen,
  goTo,
  initialRows,
  nudge,
  pickOnly,
  pickToo,
  planBody,
  planKey,
  preview,
  problems,
  setAction,
  setMessage,
  squashTogether,
  startPlan,
  steps,
  worthwhile,
  type Plan,
  type PlanRow,
} from '../src/lib/repo/rebase.ts';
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

const moved = (rows: PlanRow[], from: number, to: number): PlanRow[] => dropAt(startPlan(rows), from, to).rows;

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
    const plan = setAction(setAction(moved(rows, 2, 0), 1, 'drop'), 2, 'fixup');
    expect(foreseen('o', plan)).toEqual({ op: 'rebase', rev: 'o', revs: ['c3', 'b2'] });
  });

  it('is worth running as it is when the base moved', () => {
    expect(worthwhile(rows, rows, false)).toBe(false);
    expect(worthwhile(rows, rows, true)).toBe(true);
    expect(worthwhile(setAction(rows, 1, 'drop'), rows, false)).toBe(true);
    expect(worthwhile([], [], true)).toBe(false);
  });

  it('reorders and notices the change', () => {
    const up = moved(rows, 2, 0);
    expect(up.map((r) => r.sha)).toEqual(['c3', 'a1', 'b2']);
    expect(moved(rows, 0, 2).map((r) => r.sha)).toEqual(['b2', 'c3', 'a1']);
    expect(changed(up, rows)).toBe(true);
    expect(moved(rows, 0, 0)).toBe(rows);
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

describe('several commits of a plan at once', () => {
  const five = initialRows(['a', 'b', 'c', 'd', 'e'].map((s) => c(s, `commit ${s}`)));
  const start = startPlan(five);
  const order = (p: Plan): string => p.rows.map((r) => r.sha).join('');
  const actions = (p: Plan): string => p.rows.map((r) => r.action[0]).join('');
  const press = (p: Plan, ...keys: string[]): Plan =>
    keys.reduce((p, k) => {
      const mods = k.split('+');
      const key = mods.pop() ?? '';
      const on = (m: string): boolean => mods.includes(m);
      return planKey(p, { key: key === 'Space' ? ' ' : key, shiftKey: on('Shift'), altKey: on('Alt'), metaKey: on('Meta'), ctrlKey: on('Ctrl') }) ?? p;
    }, p);

  it('are picked with Shift and the arrows, from the row it started on', () => {
    expect(start).toMatchObject({ at: 4, picked: [] });
    const p = press(start, 'ArrowUp', 'Shift+ArrowUp', 'Shift+ArrowUp');
    expect(p).toMatchObject({ at: 1, picked: ['b', 'c', 'd'] });
    expect(press(p, 'Shift+ArrowDown').picked).toEqual(['c', 'd']);
    expect(press(p, 'Shift+End').picked).toEqual(['d', 'e']);
    expect(press(p, 'ArrowUp')).toMatchObject({ at: 0, picked: [] });
    expect(press(p, 'Meta+a').picked).toHaveLength(5);
  });

  it('are picked one by one with Space or a click', () => {
    const p = pickToo(pickToo(goTo(start, 0), 0), 2);
    expect(p.picked).toEqual(['a', 'c']);
    expect(press(p, 'Space').picked).toEqual(['a']);
    // A click picks its row, so one with ⌘ after it makes two.
    expect(pickToo(pickOnly(start, 1), 3).picked).toEqual(['b', 'd']);
    expect(pickOnly(p, 4)).toMatchObject({ at: 4, picked: ['e'], anchor: 'e' });
    expect(press(p, 'Escape').picked).toEqual([]);
    expect(planKey(start, { key: 'Escape', shiftKey: false, altKey: false, metaKey: false, ctrlKey: false })).toBeNull();
  });

  it('take an action together, and a commit that isn’t picked takes it alone', () => {
    const p = pickToo(pickToo(start, 1), 3);
    expect(actions(press(p, 'd'))).toBe('pdpdp');
    expect(acted(p, 0)).toEqual(['a']);
    expect(actions(press({ ...p, at: 0 }, 'd'))).toBe('dpppp');
    expect(press(p, 'Meta+d')).toBe(p);
  });

  it('move together and keep their order and distance', () => {
    const p = pickToo(pickToo(start, 1), 3);
    expect(order(press(p, 'Alt+ArrowUp'))).toBe('badce');
    expect(press(p, 'Alt+ArrowUp').at).toBe(2);
    expect(order(press(p, 'Alt+ArrowDown'))).toBe('acbed');
    expect(order(nudge(p, ['a', 'b'], -1))).toBe('abcde');
    expect(order(nudge(p, ['a', 'c'], -1))).toBe('acbde');
    expect(order(press(startPlan(five), 'Alt+ArrowUp'))).toBe('abced');
  });

  it('are dragged together', () => {
    const p = pickToo(pickToo(start, 1), 3);
    expect(order(dropAt(p, 1, 4))).toBe('acebd');
    expect(order(dropAt(p, 3, 0))).toBe('bdace');
    expect(dropAt(p, 1, 3)).toBe(p);
    expect(order(dropAt(p, 0, 2))).toBe('bcade');
  });

  it('become one commit, in the place of the oldest', () => {
    const p = pickToo(pickToo(pickToo(start, 4), 1), 3);
    const one = squashTogether(p, p.picked);
    expect([order(one), actions(one)]).toEqual(['abdec', 'ppssp']);
    expect(preview(one.rows).map((r) => r.from.join(''))).toEqual(['a', 'bde', 'c']);
    // The oldest was going to be dropped or folded itself.
    const fold = squashTogether({ ...p, rows: setAction(p.rows, 1, 'drop') }, p.picked);
    expect(actions(fold)).toBe('ppssp');
    expect(squashTogether(p, ['b'])).toBe(p);
  });
});
