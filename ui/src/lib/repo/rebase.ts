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

/** Moves the row at `from` to `to`. */
export function move(rows: PlanRow[], from: number, to: number): PlanRow[] {
  if (from === to || from < 0 || from >= rows.length) return rows;
  const out = [...rows];
  const [it] = out.splice(from, 1);
  if (!it) return rows;
  out.splice(Math.max(0, Math.min(out.length, to)), 0, it);
  return out;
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
