// The context menus: what each kind of thing in the Repository view can
// do. Opened by a row's menu button, a right click, or Shift F10.

import * as act from './actions.ts';
import { repo, type MenuItem } from './store.svelte.ts';
import { short } from './text.ts';
import type { Branch, LogCommit, RemoteBranch, Stash, Submodule, Tag, WorktreeRef } from './types.ts';
import { app } from '../app.svelte.ts';

const sep: MenuItem = { separator: true };

async function copy(text: string, what: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    repo.say(`Copied ${what}.`);
  } catch {
    repo.say('The browser didn’t allow copying here.');
  }
}

const current = (): string => repo.state?.head.branch ?? 'HEAD';

export function branchMenu(b: Branch): MenuItem[] {
  const items: MenuItem[] = [];
  if (!b.current) items.push({ label: `Check out ${b.name}`, run: () => act.checkoutBranch(b.name) });
  items.push({ label: 'Show its commits only', run: () => repo.setQuery({ scope: 'refs', refs: [b.name] }) });
  if (!b.current) {
    items.push(
      { label: `Merge ${b.name} into ${current()}`, run: () => act.merge(b.name) },
      { label: `Rebase ${current()} onto ${b.name}`, run: () => act.rebaseOnto(b.name) },
    );
  }
  items.push(
    sep,
    { label: `Push ${b.name}…`, run: () => act.push(b.name) },
    { label: b.upstream ? `Change tracking (${b.upstream})…` : 'Track a remote branch…', run: () => act.setUpstream(b) },
  );
  if (b.upstream && b.behind > 0 && b.ahead === 0) {
    items.push({ label: `Fast-forward to ${b.upstream}`, run: () => act.fastForward(b) });
  }
  items.push(
    sep,
    { label: 'New branch from here…', run: () => act.newBranch(b.name) },
    { label: 'New tag here…', run: () => act.newTag(b.sha) },
    { label: `Rename ${b.name}…`, run: () => act.renameBranch(b.name) },
    { label: `Delete ${b.name}…`, run: () => act.deleteBranches([b.name]), danger: true, disabled: b.current },
    sep,
    { label: 'Copy name', run: () => void copy(b.name, 'the branch name') },
  );
  return items;
}

export function remoteMenu(name: string): MenuItem[] {
  return [
    { label: `Fetch from ${name}`, run: () => void repo.write('Fetch', 'fetch', { remote: name, prune: true }, `Fetched from ${name}.`) },
    { label: `Edit ${name}…`, run: () => act.editRemote(name) },
    { label: `Remove ${name}…`, run: () => act.removeRemote(name), danger: true },
    sep,
    { label: 'Add a remote…', run: () => act.addRemote() },
  ];
}

export function remoteBranchMenu(rb: RemoteBranch): MenuItem[] {
  return [
    { label: `Check out ${rb.full}`, run: () => act.checkoutRemote(rb) },
    { label: 'Show its commits only', run: () => repo.setQuery({ scope: 'refs', refs: [rb.full] }) },
    { label: `Merge ${rb.full} into ${current()}`, run: () => act.merge(rb.full) },
    { label: `Rebase ${current()} onto ${rb.full}`, run: () => act.rebaseOnto(rb.full) },
    sep,
    { label: 'New branch from here…', run: () => act.newBranch(rb.full) },
    {
      label: 'Check out as a worktree…',
      run: () => {
        app.newWorktree();
      },
    },
    { label: `Delete ${rb.full} on ${rb.remote}…`, run: () => act.deleteRemoteBranch(rb), danger: true },
    sep,
    { label: 'Copy name', run: () => void copy(rb.full, 'the branch name') },
  ];
}

export function tagMenu(t: Tag): MenuItem[] {
  return [
    { label: `Show ${t.name}`, run: () => repo.showCommit(t.sha) },
    { label: `Check out ${t.name}`, run: () => act.checkoutCommit(t.sha) },
    { label: `Merge ${t.name} into ${current()}`, run: () => act.merge(t.name) },
    sep,
    { label: `Push ${t.name}…`, run: () => act.pushTag(t.name) },
    { label: `Delete ${t.name}…`, run: () => act.deleteTags([t.name]), danger: true },
    sep,
    { label: 'Copy name', run: () => void copy(t.name, 'the tag name') },
  ];
}

export function stashMenu(s: Stash): MenuItem[] {
  return [
    { label: 'Show changes', run: () => showStash(s.index) },
    { label: 'Apply', run: () => act.stashApply(s.index, false) },
    { label: 'Pop (apply and drop)', run: () => act.stashApply(s.index, true) },
    sep,
    { label: 'Drop…', run: () => act.stashDrop([s.index]), danger: true },
  ];
}

export function showStash(index: number): void {
  repo.mode = 'stash';
  repo.stash = index;
}

export function worktreeMenu(w: WorktreeRef): MenuItem[] {
  return [
    {
      label: w.current ? 'Shown now' : 'Show this worktree',
      disabled: w.current,
      run: () => app.openRepo(app.repo, w.main ? null : w.path),
    },
    { label: 'Copy path', run: () => void copy(w.path, 'the path') },
  ];
}

export function submoduleMenu(m: Submodule): MenuItem[] {
  return [
    { label: 'Update', run: () => void repo.write('Update submodule', 'submodule', { action: 'update', paths: [m.path] }, `Updated ${m.path}.`) },
    { label: 'Initialise', run: () => void repo.write('Initialise submodule', 'submodule', { action: 'init', paths: [m.path] }, `Initialised ${m.path}.`) },
    { label: 'Copy path', run: () => void copy(m.path, 'the path') },
  ];
}

export function commitMenu(c: LogCommit): MenuItem[] {
  const picked = repo.picked.length > 1 && repo.picked.includes(c.sha) ? repo.picked : [c.sha];
  const many = picked.length > 1;
  const bisecting = repo.state?.op?.kind === 'bisect';
  const items: MenuItem[] = [];
  if (bisecting) {
    items.push(
      { label: 'Mark as good', run: () => act.bisect('good', c.sha) },
      { label: 'Mark as bad', run: () => act.bisect('bad', c.sha) },
      { label: 'Skip this one', run: () => act.bisect('skip', c.sha) },
      sep,
    );
  }
  if (!many) {
    items.push(
      { label: `Check out ${short(c.sha)}`, run: () => act.checkoutCommit(c.sha) },
      { label: 'New branch here…', run: () => act.newBranch(c.sha) },
      { label: 'New tag here…', run: () => act.newTag(c.sha) },
      sep,
      { label: `Merge into ${current()}…`, run: () => act.merge(repo.nameOf(c.sha)) },
      { label: `Rebase ${current()} onto here…`, run: () => act.rebaseOnto(repo.nameOf(c.sha)) },
      { label: 'Edit the commits after this one…', run: () => act.interactive(c.sha, short(c.sha)) },
    );
    const parent = c.parents[0];
    if (parent) items.push({ label: 'Edit from this commit on…', run: () => act.interactive(parent, short(parent)) });
  }
  items.push(
    { label: many ? `Cherry-pick ${picked.length} commits onto ${current()}…` : `Cherry-pick onto ${current()}…`, run: () => act.cherryPick(picked) },
    { label: many ? `Revert ${picked.length} commits…` : 'Revert this commit…', run: () => act.revert(picked) },
  );
  if (!many) {
    items.push(
      { label: `Reset ${current()} to here…`, run: () => act.reset(c.sha), danger: true },
      sep,
      {
        label: 'Compare with HEAD',
        disabled: !repo.state?.head.sha || repo.state.head.sha === c.sha,
        run: () => {
          const head = repo.state?.head.sha;
          if (!head) return;
          repo.mode = 'history';
          repo.selected = head;
          repo.picked = [c.sha, head];
        },
      },
      { label: 'Copy SHA', run: () => void copy(c.sha, 'the SHA') },
      { label: 'Copy subject', run: () => void copy(c.subject, 'the subject') },
      {
        label: 'Copy as patch',
        run: () =>
          void repo.api
            ?.patch({ kind: 'commit', sha: c.sha })
            .then((p) => copy(p, 'the patch'))
            .catch(() => repo.say('Braid couldn’t make the patch.')),
      },
    );
    if (!bisecting) items.push({ label: 'Start bisecting', run: () => act.bisect('start') });
  }
  return items;
}

/** A file in a commit, a stash or a compare. */
export function fileMenu(path: string, rev: string | null): MenuItem[] {
  const items: MenuItem[] = [
    { label: 'Blame', run: () => showBlame(path, rev) },
    { label: 'History of this file', run: () => showHistory(path) },
  ];
  if (rev) items.push({ label: `Reset the file to ${short(rev)}…`, run: () => act.resetFile(path, rev), danger: true });
  items.push(sep, { label: 'Copy path', run: () => void copy(path, 'the path') });
  return items;
}

/** A file in Local changes. */
export function changeMenu(path: string, side: 'work' | 'index', untracked: boolean): MenuItem[] {
  const items: MenuItem[] =
    side === 'work'
      ? [
          { label: 'Stage', hint: 'S', run: () => void repo.write('Stage', 'stage', { paths: [path] }) },
          { label: untracked ? 'Delete…' : 'Discard changes…', hint: 'X', run: () => act.discard([path]), danger: true },
          { label: 'Stash this file…', run: () => act.stashPush([path]) },
        ]
      : [{ label: 'Unstage', hint: 'U', run: () => void repo.write('Unstage', 'unstage', { paths: [path] }) }];
  if (untracked) items.push({ label: 'Ignore…', run: () => act.ignore(path) });
  if (!untracked) items.push(sep, { label: 'Blame', run: () => showBlame(path, null) }, { label: 'History of this file', run: () => showHistory(path) });
  items.push(sep, { label: 'Copy path', run: () => void copy(path, 'the path') });
  return items;
}

export function showBlame(path: string, rev: string | null): void {
  repo.path = path;
  repo.rev = rev;
  repo.mode = 'blame';
}

export function showHistory(path: string): void {
  repo.path = path;
  repo.mode = 'file';
}
