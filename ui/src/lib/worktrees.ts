// Worktrees in words: the copy the worktree panel uses, the name Braid
// will give a task, and which agent sessions run in a worktree.

import type { Session, Worktree } from './types.ts';

const MAX_NAME = 48;

/**
 * The worktree name Braid makes from a task name, the same way
 * `braid_ws::worktree::slug` does: lowercase letters, digits and single
 * dashes, at most 48 characters. Null if nothing is left.
 */
export function slug(name: string): string | null {
  let out = '';
  for (const c of name.toLowerCase()) {
    if (out.length >= MAX_NAME) break;
    if (/^[a-z0-9]$/.test(c)) out += c;
    else if (out && !out.endsWith('-')) out += '-';
  }
  out = out.replace(/-+$/, '');
  return out || null;
}

/** "3 changed · 2 ahead of main · 1 behind main", or "No changes yet". */
export function summary(w: Worktree): string {
  const parts: string[] = [];
  if (w.changed > 0) parts.push(`${w.changed} changed`);
  if (w.base && w.ahead) parts.push(`${w.ahead} ahead of ${w.base}`);
  if (w.base && w.behind) parts.push(`${w.behind} behind ${w.base}`);
  return parts.length ? parts.join(' · ') : 'No changes yet';
}

export interface Tag {
  label: string;
  /** The `bd-badge` modifier; status always has a word, never colour alone. */
  tone: '' | 'warn' | 'crit' | 'accent';
}

/** State badges, most pressing first. */
export function tags(w: Worktree): Tag[] {
  const out: Tag[] = [];
  if (w.missing) out.push({ label: 'Folder gone', tone: 'crit' });
  if (w.setup === 'running') out.push({ label: 'Setting up', tone: 'accent' });
  if (w.setup === 'failed') out.push({ label: 'Setup failed', tone: 'crit' });
  if (w.locked) out.push({ label: 'Locked', tone: 'warn' });
  if (w.parked) out.push({ label: 'Parked', tone: '' });
  return out;
}

/** "Setup failed (exit 1)." */
export function setupFailure(w: Worktree): string {
  return w.setup_code === null ? 'Setup didn’t finish.' : `Setup failed (exit ${w.setup_code}).`;
}

/** `web.worktrees/fix-cart` for Braid's own, else the folder name. */
export function shortPath(w: Worktree): string {
  const parts = w.path.split('/').filter(Boolean);
  const parent = parts[parts.length - 2];
  return parent?.endsWith('.worktrees') ? `${parent}/${w.name}` : w.name;
}

/** Sessions working inside the worktree's folder, live ones first. */
export function sessionsIn(w: Worktree, sessions: Session[]): Session[] {
  const root = w.path.replace(/\/+$/, '');
  return sessions
    .filter((s) => s.cwd === root || s.cwd.startsWith(`${root}/`))
    .sort((a, b) => Number(a.state === 'ended') - Number(b.state === 'ended') || b.last - a.last);
}

/** Live worktrees, then parked ones, each by repo and name. */
export function split(list: Worktree[]): { live: Worktree[]; parked: Worktree[] } {
  const order = (a: Worktree, b: Worktree) => a.repo_name.localeCompare(b.repo_name) || a.name.localeCompare(b.name);
  return {
    live: list.filter((w) => !w.parked).sort(order),
    parked: list.filter((w) => w.parked).sort(order),
  };
}

/** What braidd said a removal would lose (its 409 answer). */
export interface Loss {
  message: string;
  uncommitted: string[];
  commits: number;
}

export function lossFrom(body: Record<string, unknown>, fallback: string): Loss {
  const uncommitted = Array.isArray(body.uncommitted) ? body.uncommitted.filter((p): p is string => typeof p === 'string') : [];
  return {
    message: typeof body.error === 'string' ? body.error : fallback,
    uncommitted,
    commits: typeof body.commits === 'number' ? body.commits : 0,
  };
}
