// Folders of repos in words: what the "Add a workspace" screen says about
// what Braid found.

import type { FolderPreview, FoundRepo } from './types.ts';

/** "1 repo", "3 repos". */
export function count(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? '' : 's'}`;
}

/** Repos by group, groups in the order braidd found them. */
export function byGroup(repos: FoundRepo[]): { group: string; names: string[] }[] {
  const out: { group: string; names: string[] }[] = [];
  for (const r of repos) {
    const g = out.find((x) => x.group === r.group);
    if (g) g.names.push(r.name);
    else out.push({ group: r.group, names: [r.name] });
  }
  return out;
}

/** "3 repos in 2 groups", "1 repo". */
export function found(p: FolderPreview): string {
  const n = p.repos.length;
  if (n === 0) return 'No git repos';
  const groups = byGroup(p.repos).length;
  return groups > 1 ? `${count(n, 'repo')} in ${groups} groups` : count(n, 'repo');
}

/** A suggestion's repos, then a few names: "api, web, sdk and 4 more". */
export function sample(names: string[], total: number): string {
  const more = total - names.length;
  return more > 0 ? `${names.join(', ')} and ${more} more` : names.join(', ');
}
