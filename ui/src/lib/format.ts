import type { Graph } from './graph.ts';
import { changedIn, type Mapped } from './map/mapped.ts';
import { isContainer, type MapNode } from './types.ts';

const numbers = new Intl.NumberFormat('en');

export const formatNumber = (n: number): string => numbers.format(n);

export function formatCount(n: number, unit: string): string {
  return `${numbers.format(n)} ${n === 1 ? unit : `${unit}s`}`;
}

/** "38% by agents", when any line's author is known. */
function share(n: MapNode): string | null {
  if (!n.lines || n.ai + n.mixed + n.human === 0) return null;
  return `${Math.round((n.ai / n.lines) * 100)}% by agents`;
}

/** "340 lines changed in 24 h", or in the commit or comparison shown. */
function changed(n: MapNode, mapped: Mapped | null): string {
  const c = changedIn(n, mapped);
  const where = mapped?.request.name ?? '24 h';
  if (c.lines) return `${formatCount(c.lines, 'line')} changed in ${where}`;
  if (c.files) return `changed in ${where}, no lines counted`;
  return `no change in ${where}`;
}

/** "1,204 lines · 38 files · 340 lines changed in 24 h · 12% by agents" */
export function facts(n: MapNode, mapped: Mapped | null = null): string {
  const parts = [formatCount(n.lines, 'line')];
  if (isContainer(n.kind)) parts.push(formatCount(n.files, 'file'));
  parts.push(changed(n, mapped));
  const s = share(n);
  if (s) parts.push(s);
  if (n.binary) parts.push('binary');
  return parts.join(' · ');
}

/** One line a screen reader announces for the selection. */
export function describe(graph: Graph, n: MapNode, mapped: Mapped | null = null): string {
  const parts = [graph.displayPath(n.id), n.kind];
  if (isContainer(n.kind)) parts.push(formatCount(n.files, 'file'));
  else parts.push(formatCount(n.lines, 'line'));
  parts.push(changed(n, mapped));
  const s = share(n);
  if (s) parts.push(s);
  return parts.join(' · ');
}

export function ago(unixSeconds: number, now = Date.now() / 1000): string {
  const s = Math.max(0, now - unixSeconds);
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  const days = Math.floor(s / 86400);
  if (days < 30) return days === 1 ? 'yesterday' : `${days} days ago`;
  return new Date(unixSeconds * 1000).toLocaleDateString('en', { day: 'numeric', month: 'short', year: 'numeric' });
}

export const isMac = (): boolean => /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
