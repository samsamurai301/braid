// Which branches "Clean up branches" offers: merged ones ticked, ones whose
// upstream is gone left for the person to tick (they may hold commits no
// other branch has). Never the current branch or the one merged into.

import type { Stale } from './types.ts';

export interface StaleChoice {
  name: string;
  kind: 'merged' | 'gone';
  checked: boolean;
}

export function staleChoices(st: Stale, current: string | null): StaleChoice[] {
  const skip = new Set([st.into, current ?? '']);
  const seen = new Set<string>();
  const out: StaleChoice[] = [];
  for (const name of st.merged) {
    if (skip.has(name) || seen.has(name)) continue;
    seen.add(name);
    out.push({ name, kind: 'merged', checked: true });
  }
  for (const name of st.gone) {
    if (skip.has(name) || seen.has(name)) continue;
    seen.add(name);
    out.push({ name, kind: 'gone', checked: false });
  }
  return out.sort((a, b) => (a.kind === b.kind ? a.name.localeCompare(b.name) : a.kind === 'merged' ? -1 : 1));
}
