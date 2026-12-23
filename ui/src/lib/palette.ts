// The command palette's own actions. Those about the map show it first:
// from the Repository view they would otherwise change what nobody sees.

import { context, needs } from './agents.ts';
import { app } from './app.svelte.ts';
import type { Kind } from './types.ts';

/** A query's words. */
export const words = (q: string): string[] => q.toLowerCase().split(/\s+/).filter(Boolean);

/** A label to compare by: no capitals, no dots at the end. */
export const plain = (label: string): string => label.toLowerCase().replace(/…$/, '').trim();

/** The items that have every word of the query, best first: the label
 * itself, what starts with the query, what has it, then the rest. */
export function matches<T extends { label: string; detail?: string }>(items: T[], query: string): T[] {
  const ws = words(query);
  const q = plain(ws.join(' '));
  if (!ws.length) return items;
  const rank = (x: T): number => {
    const label = plain(x.label);
    const all = `${label} ${x.detail?.toLowerCase() ?? ''}`;
    if (!ws.every((w) => all.includes(w.replace(/…$/, '')))) return -1;
    if (label === q) return 0;
    if (label.startsWith(q)) return 1;
    if (label.includes(q)) return 2;
    return ws.every((w) => label.includes(w)) ? 3 : 4;
  };
  return items
    .map((x, i) => ({ x, i, at: rank(x) }))
    .filter((r) => r.at >= 0)
    .sort((a, b) => a.at - b.at || a.i - b.i)
    .map((r) => r.x);
}

export interface Item {
  id: string;
  label: string;
  detail?: string;
  hint?: string;
  kind: Kind | 'action' | 'git' | 'commit';
  run(): void;
}

const onMap = (run: () => unknown) => (): void => {
  app.openMap();
  run();
};

export function paletteActions(): Item[] {
  const list: Item[] = [
    app.view === 'repo'
      ? { id: 'a:map', label: 'Show the map', hint: 'g m', kind: 'action', run: () => app.openMap() }
      : { id: 'a:repo', label: 'Open the repository view', detail: 'Branches, commits, changes: the git client.', hint: 'g r', kind: 'action', run: () => app.openRepo() },
    { id: 'a:changes', label: 'Changes lens', hint: '1', kind: 'action', run: onMap(() => (app.lens = 'changes')) },
    ...(app.mapped
      ? [{ id: 'a:24h', label: 'Changes lens: back to the last 24 hours', detail: `Shows ${app.mapped.request.name} now`, kind: 'action' as const, run: onMap(() => ((app.mapped = null), (app.lens = 'changes'))) }]
      : []),
    { id: 'a:ai', label: 'AI share lens', hint: '2', kind: 'action', run: onMap(() => (app.lens = 'ai')) },
    { id: 'a:agents-lens', label: 'Agents lens', detail: 'Where agents wrote last.', hint: '3', kind: 'action', run: onMap(() => (app.lens = 'agents')) },
    {
      id: 'a:inbox',
      label: 'Show the inbox',
      kind: 'action',
      run: onMap(() => app.openAgents('inbox')),
    },
    { id: 'a:fleet', label: 'Show the fleet', kind: 'action', run: onMap(() => app.openAgents('fleet')) },
    { id: 'a:usage', label: 'Show agent usage and cost', hint: 'U', kind: 'action', run: onMap(() => app.openAgents('usage')) },
    { id: 'a:worktrees', label: 'Show worktrees', hint: 'W', kind: 'action', run: onMap(() => app.openAgents('worktrees')) },
    {
      id: 'a:new-worktree',
      label: 'New worktree',
      detail: 'A worktree and branch for one task, set up and ready for an agent.',
      kind: 'action',
      run: onMap(() => app.newWorktree()),
    },
    {
      id: 'a:panel',
      label: app.panel ? 'Hide details' : 'Show details',
      hint: 'I',
      kind: 'action',
      run: onMap(() => (app.panel = !app.panel)),
    },
    { id: 'a:fit', label: 'Fit workspace', hint: 'F', kind: 'action', run: onMap(() => app.controls?.fit()) },
    { id: 'a:in', label: 'Zoom in', hint: '+', kind: 'action', run: onMap(() => app.controls?.zoom(1.6)) },
    { id: 'a:out', label: 'Zoom out', hint: '−', kind: 'action', run: onMap(() => app.controls?.zoom(1 / 1.6)) },
    {
      id: 'a:tidy',
      label: 'Tidy the layout',
      detail: 'Lays repos out again by size. Positions change for everyone sharing map.json.',
      kind: 'action',
      run: onMap(() => void app.tidy()),
    },
    { id: 'a:system', label: 'Theme: match the system', kind: 'action', run: () => app.setTheme('system') },
    { id: 'a:light', label: 'Theme: light', kind: 'action', run: () => app.setTheme('light') },
    { id: 'a:dark', label: 'Theme: dark', kind: 'action', run: () => app.setTheme('dark') },
  ];
  for (const s of app.sessions.filter((x) => x.inbox)) {
    list.push({
      id: `s:${s.id}`,
      label: `${s.name}: ${needs(s)}`,
      detail: context(s),
      kind: 'action',
      run: onMap(() => {
        app.showSession(s);
        app.openAgents('inbox');
      }),
    });
  }
  for (const w of app.workspaces) {
    if (w.id === app.ws) continue;
    list.push({
      id: `w:${w.id}`,
      label: `Open ${w.name}`,
      detail: w.root,
      kind: 'workspace',
      run: () => app.open(w.id),
    });
  }
  list.push({
    id: 'w:add',
    label: 'Add a workspace',
    detail: 'Map another folder of repos',
    kind: 'workspace',
    run: () => (app.adding = true),
  });
  const current = app.workspace;
  if (current) {
    list.push({
      id: 'a:forget',
      label: `Stop mapping ${current.name}`,
      detail: 'Braid forgets it. The folder and its braid.toml stay as they are.',
      kind: 'action',
      run: () =>
        void app.forgetWorkspace().catch((e: unknown) => app.say(e instanceof Error ? e.message : 'Can’t reach braidd.')),
    });
  }
  return list;
}
