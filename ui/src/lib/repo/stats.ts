// Repository statistics shaped for drawing: bar heights on the lens scale,
// weekday and hour labels, months with the commits that carry agent lines.

import type { Stats } from './types.ts';

export const WEEKDAYS = ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'];

/** A value's step on the five-step lens scale (1 lightest, 5 darkest);
 * 0 for nothing at all. */
export function level(value: number, max: number): 0 | 1 | 2 | 3 | 4 | 5 {
  if (value <= 0 || max <= 0) return 0;
  return Math.min(5, Math.max(1, Math.ceil((value / max) * 5))) as 1 | 2 | 3 | 4 | 5;
}

/** A bar's share of the tallest, 0 to 1, with a sliver for anything above 0. */
export function share(value: number, max: number): number {
  if (value <= 0 || max <= 0) return 0;
  return Math.max(0.02, value / max);
}

export function hourLabel(h: number): string {
  return `${String(h).padStart(2, '0')}:00`;
}

/** `2026-12` as `Dec 2026`. */
export function monthLabel(month: string): string {
  const [y, m] = month.split('-').map(Number);
  if (!y || !m) return month;
  return new Date(Date.UTC(y, m - 1, 1)).toLocaleDateString('en', { month: 'short', year: 'numeric', timeZone: 'UTC' });
}

/** The authors shown as bars: the busiest few, the rest summed. */
export function topAuthors(s: Stats, keep = 12): { name: string; commits: number; others: boolean }[] {
  const top = s.authors.slice(0, keep).map((a) => ({ name: a.name, commits: a.commits, others: false }));
  const rest = s.authors.slice(keep);
  if (rest.length) {
    top.push({ name: `${rest.length} others`, commits: rest.reduce((n, a) => n + a.commits, 0), others: true });
  }
  return top;
}

/** The share of commits that carry agent lines, as a whole percentage. */
export function aiShare(s: Stats): number {
  return s.commits ? Math.round((s.ai_commits / s.commits) * 100) : 0;
}

/** The busiest weekday and hour, in words. */
export function busiest(s: Stats): string | null {
  if (!s.commits) return null;
  const d = s.weekdays.indexOf(Math.max(...s.weekdays));
  const h = s.hours.indexOf(Math.max(...s.hours));
  return `Busiest on ${WEEKDAYS[d] ?? 'no day'}s, around ${hourLabel(h)}.`;
}
