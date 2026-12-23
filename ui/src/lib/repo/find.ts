// What the palette finds in the Repository view. The actions come from the
// menus themselves, so whatever a branch, a tag, a stash, a commit or a
// file can do by a right click can be typed as well, and the two can't
// drift apart.

import { app, type PaletteAction } from '../app.svelte.ts';
import { ago } from '../format.ts';
import { matches, plain, words } from '../palette.ts';
import { fixedActions } from './actions.ts';
import * as menus from './menus.ts';
import { defaultQuery, repo, type MenuItem } from './store.svelte.ts';
import { short } from './text.ts';

/** Things whose menus are built for a query that doesn't name any. */
const UNNAMED = 30;
/** Things named by the query whose menus are built. */
const NAMED = 200;
const COMMITS = 6;
const FILES = 6;

/** The named ones a query means, else the first few. */
function meant<T>(list: T[], name: (x: T) => string, q: string[]): T[] {
  const named = list.filter((x) => {
    const n = name(x).toLowerCase();
    return q.some((w) => n.includes(w));
  });
  return named.length ? named.slice(0, NAMED) : list.slice(0, UNNAMED);
}

/** Every action there is, about whatever the query names. */
export function findActions(query: string): PaletteAction[] {
  const q = words(query);
  const out = new Map<string, PaletteAction>();
  const fixed = fixedActions();
  for (const a of fixed) out.set(plain(a.label), a);

  /** A menu's items. `about` says what they act on when the label doesn't. */
  const add = (kind: string, name: string, about: string, items: MenuItem[] | null): void => {
    items?.forEach((it, i) => {
      if (!('label' in it) || it.disabled) return;
      const says = !name || it.label.includes(name);
      const key = says ? plain(it.label) : `${plain(it.label)}\u0001${about}`;
      // The list's own wording for the same thing comes first.
      if (out.has(key) || (!name && fixed.some((a) => words(plain(it.label)).every((w) => plain(a.label).includes(w))))) return;
      out.set(key, { id: `m:${kind}:${name}:${i}`, label: it.label, detail: !about || (says && about.endsWith(name)) ? undefined : about, hint: it.hint, run: it.run });
    });
  };

  add('more', '', '', menus.toolbarMore());
  add('branches', '', '', menus.branchesMenu());
  add('stashes', '', '', menus.stashesMenu());
  add('lfs', '', '', menus.lfsMenu().map((i) => ('label' in i ? { ...i, label: `Git LFS: ${i.label}` } : i)));

  const picked = repo.log?.commits.find((c) => c.sha === repo.selected);
  if (picked && repo.stashAt(picked.sha) === null) add('commit', short(picked.sha), `${short(picked.sha)} ${picked.subject}`, menus.commitMenu(picked));
  if (repo.change) {
    const { path, from } = repo.change;
    const f = repo.files.find((x) => x.path === path);
    if (f) add('change', path, path, menus.changeMenu(path, from, f.index === '?', f.orig));
  }
  if (repo.path && (repo.mode === 'blame' || repo.mode === 'file')) add('file', repo.path, repo.path, menus.fileMenu(repo.path, repo.rev));

  for (const other of app.workspace?.repos ?? []) {
    if (other.id === app.repo || other.error) continue;
    out.set(`repo:${other.id}`, { id: `m:repo:${other.id}`, label: `Go to ${other.name}`, detail: 'Another repo of this workspace', run: () => app.openRepo(other.id) });
  }

  const r = repo.refs;
  if (r) {
    // The current branch first: without a name, an action is about it.
    const branches = [...r.branches].sort((a, b) => Number(b.current) - Number(a.current));
    for (const b of meant(branches, (x) => x.name, q)) add('branch', b.name, `Branch ${b.name}`, menus.branchMenu(b));
    for (const m of r.remotes) add('remote', m.name, `Remote ${m.name}`, menus.remoteMenu(m.name));
    for (const b of meant(r.remotes.flatMap((m) => m.branches), (x) => x.full, q)) add('remote-branch', b.full, `Branch ${b.full}`, menus.remoteBranchMenu(b));
    for (const t of meant(r.tags, (x) => x.name, q)) add('tag', t.name, `Tag ${t.name}`, menus.tagMenu(t));
    for (const s of meant(r.stashes, (x) => x.message, q)) add('stash', `stash@{${s.index}}`, `stash@{${s.index}} ${s.message}`, menus.stashMenu(s));
    for (const w of meant(r.worktrees, (x) => x.path, q)) add('worktree', w.path, `Worktree ${w.path}`, menus.worktreeMenu(w));
    for (const m of meant(r.submodules, (x) => x.path, q)) add('submodule', m.path, `Submodule ${m.path}`, menus.submoduleMenu(m));
  }
  for (const a of repo.flow?.active ?? []) add('flow', a.branch, `Git Flow ${a.kind} ${a.name}`, menus.flowBranchMenu(a.kind, a.name, a.branch));
  for (const p of repo.lfs?.patterns ?? []) add('lfs-pattern', p, `Git LFS ${p}`, menus.lfsPatternMenu(p));

  return matches([...out.values()], query);
}

const VERBS = {
  blame: { label: 'Blame', run: (p: string) => menus.showBlame(p, null) },
  history: { label: 'History of', run: (p: string) => menus.showHistory(p) },
} as const;

/** Commits by message or SHA, and files by name: `blame cart` blames. */
export async function findThings(query: string): Promise<(PaletteAction & { kind: 'commit' | 'file' })[]> {
  const api = repo.api;
  const q = query.trim();
  if (!api || q.length < 2) return [];
  const [first = '', ...rest] = q.split(/\s+/);
  const verb = rest.length ? VERBS[first.toLowerCase() as keyof typeof VERBS] : undefined;
  const [log, files] = await Promise.all([
    verb ? null : api.log({ ...defaultQuery(), q, limit: COMMITS }).catch(() => null),
    api.files(verb ? rest.join(' ') : q, FILES).catch(() => ({ files: [] })),
  ]);
  const commits = (log?.commits ?? []).filter((c) => !log?.found || c.sha === log.found).slice(0, COMMITS);
  return [
    ...files.files.map((path) => {
      const name = path.slice(path.lastIndexOf('/') + 1);
      const changed = repo.files.find((f) => f.path === path && !f.conflict);
      if (!verb && changed) {
        const from = changed.work === '.' ? ('index' as const) : ('work' as const);
        const show = (): void => {
          repo.change = { path, from };
          repo.mode = 'changes';
        };
        return { id: `f:${path}`, kind: 'file' as const, label: `Changes in ${name}`, detail: path, run: show };
      }
      const v = verb ?? VERBS.history;
      return { id: `f:${path}`, kind: 'file' as const, label: `${v.label} ${name}`, detail: path, run: () => v.run(path) };
    }),
    ...commits.map((c) => ({
      id: `c:${c.sha}`,
      kind: 'commit' as const,
      label: c.subject,
      detail: `${short(c.sha)} · ${c.author} · ${ago(c.time)}`,
      run: () => repo.showCommit(c.sha),
    })),
  ];
}
