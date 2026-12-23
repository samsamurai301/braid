// Interactive rebase plans: the person reorders commits and picks an action
// for each; braidd turns the steps into git's own todo list.

import type { Branch, LogCommit, PredictAsk, RebasePlan, Step, StepAction } from './types.ts';

export interface PlanRow {
  sha: string;
  subject: string;
  author: string;
  action: StepAction;
  /** A new message for reword or squash; null keeps git's. */
  message: string | null;
  /** Other branches on this commit, which can move along with it. */
  branches: string[];
}

export const ACTIONS: { id: StepAction; label: string; key: string; help: string }[] = [
  { id: 'pick', label: 'Pick', key: 'p', help: 'Keep the commit as it is' },
  { id: 'reword', label: 'Reword', key: 'r', help: 'Keep the changes, change the message' },
  { id: 'edit', label: 'Edit', key: 'e', help: 'Stop after this commit to change it' },
  { id: 'squash', label: 'Squash', key: 's', help: 'Fold into the commit before, combining messages' },
  { id: 'fixup', label: 'Fixup', key: 'f', help: 'Fold into the commit before, keeping its message' },
  { id: 'drop', label: 'Drop', key: 'd', help: 'Leave the commit out' },
];

export function actionForKey(key: string): StepAction | null {
  return ACTIONS.find((a) => a.key === key.toLowerCase())?.id ?? null;
}

/** The rows for a plan. `branches` are the repo's: the one checked out here
 * is the one rebased, and one checked out in another worktree stays. */
export function initialRows(plan: RebasePlan | LogCommit[], branches: Branch[] = []): PlanRow[] {
  const commits = Array.isArray(plan) ? plan : plan.commits;
  const free = branches.filter((b) => !b.current && !b.worktree);
  return commits.map((c) => ({
    sha: c.sha,
    subject: c.subject,
    author: c.author,
    action: 'pick',
    message: null,
    branches: free.filter((b) => b.sha === c.sha).map((b) => b.name),
  }));
}

/** The plan as it's being edited: its rows, the one with the focus, and the
 * commits picked to act on together, from `anchor` on for a range. */
export interface Plan {
  rows: PlanRow[];
  at: number;
  picked: string[];
  anchor: string | null;
}

export function startPlan(rows: PlanRow[]): Plan {
  const at = Math.max(0, rows.length - 1);
  return { rows, at, picked: [], anchor: rows[at]?.sha ?? null };
}

/** The commits an action on row `i` is for: every picked one when it's
 * among them, else that one alone. In the plan's order. */
export function acted(p: Plan, i: number): string[] {
  const sha = p.rows[i]?.sha;
  if (!sha) return [];
  return p.picked.includes(sha) ? p.rows.filter((r) => p.picked.includes(r.sha)).map((r) => r.sha) : [sha];
}

const focusOn = (p: Plan, rows: PlanRow[], sha: string | undefined): Plan => ({ ...p, rows, at: Math.max(0, rows.findIndex((r) => r.sha === sha)) });

/** Picks from the anchor to row `to`. */
export function pickTo(p: Plan, to: number): Plan {
  const a = p.rows.findIndex((r) => r.sha === p.anchor);
  const from = a < 0 ? p.at : a;
  const picked = p.rows.slice(Math.min(from, to), Math.max(from, to) + 1).map((r) => r.sha);
  return { ...p, at: to, picked, anchor: p.rows[from]?.sha ?? null };
}

/** Picks row `i` too, or no longer. */
export function pickToo(p: Plan, i: number): Plan {
  const sha = p.rows[i]?.sha;
  if (!sha) return p;
  const picked = p.picked.includes(sha) ? p.picked.filter((s) => s !== sha) : [...p.picked, sha];
  return { ...p, at: i, picked, anchor: sha };
}

/** Goes to row `i` and picks nothing. */
export function goTo(p: Plan, i: number): Plan {
  const at = Math.max(0, Math.min(p.rows.length - 1, i));
  return { ...p, at, picked: [], anchor: p.rows[at]?.sha ?? null };
}

/** Picks row `i` alone, as a click on it does. */
export function pickOnly(p: Plan, i: number): Plan {
  const next = goTo(p, i);
  return { ...next, picked: next.anchor ? [next.anchor] : [] };
}

export function setActions(p: Plan, shas: string[], action: StepAction): Plan {
  return { ...p, rows: p.rows.reduce((rows, r, i) => (shas.includes(r.sha) ? setAction(rows, i, action) : rows), p.rows) };
}

/** Moves commits one row up or down, past the ones that stay; those that
 * have nowhere to go wait for the others. */
export function nudge(p: Plan, shas: string[], by: 1 | -1): Plan {
  const rows = [...p.rows];
  const order = rows.map((_, i) => i);
  for (const i of by < 0 ? order : order.reverse()) {
    const [here, there] = [rows[i], rows[i + by]];
    if (here && there && shas.includes(here.sha) && !shas.includes(there.sha)) [rows[i], rows[i + by]] = [there, here];
  }
  return focusOn(p, rows, p.rows[p.at]?.sha);
}

/** Drops commits, dragged by row `from`, where row `to` is; they end up
 * next to each other. */
export function dropAt(p: Plan, from: number, to: number): Plan {
  const shas = acted(p, from);
  const onto = p.rows[to]?.sha;
  if (!onto || shas.includes(onto)) return p;
  const rest = p.rows.filter((r) => !shas.includes(r.sha));
  const at = rest.findIndex((r) => r.sha === onto) + (from < to ? 1 : 0);
  const rows = [...rest.slice(0, at), ...p.rows.filter((r) => shas.includes(r.sha)), ...rest.slice(at)];
  return focusOn(p, rows, p.rows[from]?.sha);
}

/** Makes one commit of several: the others move up to the oldest and are
 * squashed into it. */
export function squashTogether(p: Plan, shas: string[]): Plan {
  const [first, ...others] = p.rows.filter((r) => shas.includes(r.sha));
  if (!first || !others.length) return p;
  const keeps = first.action === 'pick' || first.action === 'reword' || first.action === 'edit';
  const folded = others.map((r): PlanRow => (r.action === 'squash' ? r : { ...r, action: 'squash', message: null }));
  const rows = p.rows
    .filter((r) => r === first || !others.includes(r))
    .flatMap((r) => (r === first ? [keeps ? r : { ...r, action: 'pick' as const, message: null }, ...folded] : [r]));
  return focusOn(p, rows, first.sha);
}

export interface PlanKey {
  key: string;
  shiftKey: boolean;
  altKey: boolean;
  metaKey: boolean;
  ctrlKey: boolean;
}

/** The plan after a key on the row with the focus, or null for a key that
 * isn't the plan's. */
export function planKey(p: Plan, e: PlanKey): Plan | null {
  const by = e.key === 'ArrowUp' ? -1 : e.key === 'ArrowDown' ? 1 : 0;
  if (e.altKey) return by ? nudge(p, acted(p, p.at), by) : null;
  if (e.metaKey || e.ctrlKey) {
    if (e.key.toLowerCase() === 'a') return { ...p, picked: p.rows.map((r) => r.sha) };
    return e.ctrlKey && e.key === ' ' ? pickToo(p, p.at) : null;
  }
  const to = by ? p.at + by : e.key === 'Home' ? 0 : e.key === 'End' ? p.rows.length - 1 : null;
  if (to !== null) return e.shiftKey ? pickTo(p, Math.max(0, Math.min(p.rows.length - 1, to))) : goTo(p, to);
  if (e.key === ' ') return pickToo(p, p.at);
  if (e.key === 'Escape') return p.picked.length ? { ...p, picked: [] } : null;
  const action = actionForKey(e.key);
  return action ? setActions(p, acted(p, p.at), action) : null;
}

export function setAction(rows: PlanRow[], i: number, action: StepAction): PlanRow[] {
  return rows.map((r, j) => (j === i ? { ...r, action, message: action === 'reword' || action === 'squash' ? r.message : null } : r));
}

export function setMessage(rows: PlanRow[], i: number, message: string | null): PlanRow[] {
  return rows.map((r, j) => (j === i ? { ...r, message } : r));
}

/** What would stop the rebase from starting. */
export function problems(rows: PlanRow[]): string[] {
  const out: string[] = [];
  const kept = rows.filter((r) => r.action !== 'drop');
  if (rows.length && !kept.length) out.push('Every commit is dropped. Reset the branch instead if that’s what you want.');
  const first = kept[0];
  if (first && (first.action === 'squash' || first.action === 'fixup')) {
    out.push(`${first.action === 'squash' ? 'Squash' : 'Fixup'} needs a commit before it to fold into.`);
  }
  for (const r of rows) {
    if (r.action === 'reword' && r.message !== null && !r.message.trim()) {
      out.push(`The new message for ${r.sha.slice(0, 7)} is empty.`);
    }
  }
  return out;
}

export interface Result {
  subject: string;
  /** The commits folded into this one, oldest first. */
  from: string[];
  /** Stops here for editing. */
  stops: boolean;
  /** Other branches that end up here when they move along. */
  branches: string[];
}

/** The commits the rebase would leave, oldest first. A branch on a folded
 * commit follows it; one on a dropped commit moves to the one before. */
export function preview(rows: PlanRow[]): Result[] {
  const out: Result[] = [];
  for (const r of rows) {
    const last = out[out.length - 1];
    if (r.action === 'drop') {
      last?.branches.push(...r.branches);
      continue;
    }
    if ((r.action === 'squash' || r.action === 'fixup') && last) {
      last.branches.push(...r.branches);
      last.from.push(r.sha);
      if (r.action === 'squash' && r.message?.trim()) last.subject = firstLine(r.message);
      continue;
    }
    const subject = r.action === 'reword' && r.message?.trim() ? firstLine(r.message) : r.subject;
    out.push({ subject, from: [r.sha], stops: r.action === 'edit', branches: [...r.branches] });
  }
  return out;
}

const firstLine = (s: string): string => s.trim().split('\n')[0] ?? '';

export function steps(rows: PlanRow[]): Step[] {
  return rows.map((r) => {
    const s: Step = { sha: r.sha, action: r.action };
    if ((r.action === 'reword' || r.action === 'squash') && r.message?.trim()) s.message = r.message;
    return s;
  });
}

/** What `rebase` is sent for a plan. `onto` is the commit it lands on, or
 * null for a plan that starts at the first commit. */
export function planBody(onto: string | null, rows: PlanRow[], autostash: boolean, moveBranches: boolean): object {
  return {
    ...(onto ? { onto } : { root: true }),
    steps: steps(rows),
    autostash,
    update_refs: moveBranches && rows.some((r) => r.branches.length > 0),
  };
}

/** The plan as a question for the conflict prediction: every commit it
 * keeps, folded ones included, in its order. */
export function foreseen(onto: string | null, rows: PlanRow[]): PredictAsk {
  return { op: 'rebase', rev: onto, revs: rows.filter((r) => r.action !== 'drop').map((r) => r.sha) };
}

/** Whether the rebase would do anything: the plan changes a commit, or the
 * commits as they are would land somewhere new. */
export const worthwhile = (rows: PlanRow[], original: PlanRow[], moves: boolean): boolean => rows.length > 0 && (moves || changed(rows, original));

/** Whether the plan differs from replaying every commit as it is. */
export function changed(rows: PlanRow[], original: PlanRow[]): boolean {
  if (rows.length !== original.length) return true;
  return rows.some((r, i) => r.sha !== original[i]?.sha || r.action !== 'pick' || r.message !== null);
}
