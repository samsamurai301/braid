// The context menus: what each kind of thing in the Repository view can
// do. Opened by a row's menu button, a right click, or Shift F10.

import * as act from './actions.ts';
import { sideCount } from './collapse.ts';
import { COLUMNS, NO_COLUMNS, toggleColumn } from './columns.ts';
import * as ex from './extras.ts';
import { showOnMap } from './onmap.ts';
import { applyPatchClipboard, applyPatchFile, commitPatch, copyPatch, LOCAL, localName, patchItems, patchName, savePatch } from './patches.ts';
import { isShown, localRef, remoteRef, STASHES, tagRef, wholeRemote } from './shown.ts';
import { repo, type MenuItem } from './store.svelte.ts';
import { plural, short } from './text.ts';
import type { Branch, CommandOn, FileStatus, FlowKind, LogCommit, PatchOf, RemoteBranch, Stash, Submodule, Tag, WorktreeRef } from './types.ts';
import type { TreeNode } from './tree.ts';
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

/** Custom commands for a kind of thing, as menu items. */
function commandItems(on: CommandOn, ctx: ex.CommandContext): MenuItem[] {
  const list = ex.commandsFor(on);
  return list.length ? [sep, ...list.map((c) => ({ label: `${c.name}${c.confirm || c.inputs.length ? '…' : ''}`, run: () => ex.runCommand(c, ctx) }))] : [];
}

/** Open in the editor, a terminal, the file manager. */
function openItems(path: string | null, line: number | null = null, folder = false): MenuItem[] {
  const items: MenuItem[] = [
    { label: line ? `Open in editor at line ${line}` : 'Open in editor', run: () => void ex.openIn('editor', path, line) },
    { label: `Show in ${ex.filesName()}`, run: () => void ex.openIn('files', path) },
  ];
  if (!path || folder) items.push({ label: 'Open in terminal', run: () => void ex.openIn('terminal', path) });
  return items;
}

/** The commit list's columns: hide, show, back to usual. */
export function columnItems(): MenuItem[] {
  const c = repo.columns;
  return [
    ...COLUMNS.map((x) => ({
      label: `${c.hidden.includes(x.id) ? 'Show' : 'Hide'} ${x.id === 'sha' ? x.label : x.label.toLowerCase()}`,
      run: () => repo.setColumns(toggleColumn(c, x.id)),
    })),
    sep,
    { label: 'Reset columns', disabled: !c.hidden.length && !Object.keys(c.widths).length, run: () => repo.setColumns(NO_COLUMNS) },
  ];
}

/** Show only this ref in the graph, or show or hide it among the others. */
function shownItems(ref: string, current = false): MenuItem[] {
  const on = isShown(repo.shown, ref);
  return [
    { label: 'Show its commits only', run: () => repo.setQuery({ scope: 'refs', refs: [ref] }) },
    {
      label: on ? 'Hide in the graph' : 'Show in the graph',
      // The branch that is checked out is always there with the others.
      disabled: current && repo.query.scope !== 'refs',
      run: () => repo.showRef(ref, !on),
    },
  ];
}

/** Compare a commit or ref with HEAD and with the files on disk. */
function compareItems(rev: string, name: string, sha: string): MenuItem[] {
  const head = repo.state?.head.sha;
  return [
    { label: `Compare with ${current()}`, disabled: !head || head === sha, run: () => void repo.compareWith(rev, name) },
    { label: 'Compare with the working tree', disabled: !head, run: () => void repo.compareWith(rev, name, true) },
  ];
}

/** What a branch changed since it left the default one, on the map. */
function branchOnMap(ref: string, name: string): MenuItem {
  const main = repo.refs?.default_branch ?? repo.defaultBranch;
  return {
    label: `Show ${name} on the map`,
    disabled: name === main || name === `origin/${main}`,
    run: () => void showOnMap({ from: 'branch', sha: ref }, name, ''),
  };
}

export function branchMenu(b: Branch): MenuItem[] {
  const items: MenuItem[] = [];
  if (!b.current) items.push({ label: `Check out ${b.name}`, run: () => act.checkoutBranch(b.name) });
  if (!b.current && !b.worktree) items.push({ label: 'Check out as a worktree…', run: () => act.checkoutWorktree(b) });
  items.push(...shownItems(localRef(b.name), b.current), ...compareItems(localRef(b.name), b.name, b.sha), branchOnMap(localRef(b.name), b.name));
  if (!b.current) {
    items.push(
      { label: `Merge ${b.name} into ${current()}`, run: () => act.merge(b.name) },
      { label: `Rebase ${current()} onto ${b.name}`, run: () => act.rebaseOnto(b.name) },
    );
  }
  // What dragging this branch onto another offers, and another onto this
  // one, by key.
  items.push({ label: `Bring ${b.name} to another branch…`, run: () => ex.bring(b.name) });
  if (!b.worktree) items.push({ label: `Bring another branch to ${b.name}…`, run: () => ex.bring(null, b.name) });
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
  );
  if (b.name !== repo.defaultBranch) {
    items.push(sep, { label: `Create ${ex.prWord()} from ${b.name}…`, run: () => ex.createPullRequest(b.name) });
    items.push(...ex.reviewItems(b.name));
  }
  items.push(...commandItems('branch', { branch: b.name, sha: b.sha }));
  items.push(sep, { label: 'Copy name', run: () => void copy(b.name, 'the branch name') });
  return items;
}

/** The Stashes section itself. */
export function stashesMenu(): MenuItem[] {
  const on = isShown(repo.shown, STASHES);
  return [
    { label: 'Stash changes…', run: () => act.stashPush() },
    { label: on ? 'Hide stashes in the graph' : 'Show stashes in the graph', run: () => repo.showRef(STASHES, !on) },
  ];
}

/** The Branches section itself. */
export function branchesMenu(): MenuItem[] {
  return [
    { label: 'New branch…', run: () => act.newBranch() },
    { label: 'Clean up branches…', run: () => void ex.cleanUpBranches() },
  ];
}

export function lfsMenu(): MenuItem[] {
  const l = repo.lfs;
  const items: MenuItem[] = [];
  if (l && !l.installed) {
    items.push({ label: 'Set up Git LFS', run: () => ex.lfsInstall() });
    return items;
  }
  items.push(
    { label: 'Track files with LFS…', run: () => ex.lfsTrack() },
    { label: 'Download LFS files', run: () => ex.lfsPull() },
    { label: 'Show locks', run: () => ex.lfsShowLocks() },
    sep,
    { label: 'Prune old LFS files…', run: () => ex.lfsPrune() },
  );
  return items;
}

export function lfsPatternMenu(pattern: string): MenuItem[] {
  return [{ label: `Stop tracking ${pattern}…`, run: () => ex.lfsUntrack(pattern) }];
}

export function flowMenu(): MenuItem[] {
  const f = repo.flow;
  if (!f?.initialized) return [{ label: 'Set up Git Flow…', run: () => ex.flowInit() }];
  return [
    { label: 'Start a feature…', run: () => ex.flowStart('feature') },
    { label: 'Start a release…', run: () => ex.flowStart('release') },
    { label: 'Start a hotfix…', run: () => ex.flowStart('hotfix') },
  ];
}

export function flowBranchMenu(kind: FlowKind, name: string, branch: string): MenuItem[] {
  const b = repo.refs?.branches.find((x) => x.name === branch);
  return [
    { label: `Finish ${branch}…`, run: () => ex.flowFinish(kind, name) },
    ...(b && !b.current ? [{ label: `Check out ${branch}`, run: () => act.checkoutBranch(branch) }] : []),
    ...shownItems(localRef(branch), b?.current),
  ];
}

const fetchItems = (): MenuItem[] => [
  { label: 'Fetch all repos', run: () => void act.fetchAll() },
  { label: 'Fetch in the background…', run: () => void act.autoFetch() },
];

export function remotesMenu(): MenuItem[] {
  return [{ label: 'Fetch…', run: () => act.fetch() }, ...fetchItems(), sep, { label: 'Add a remote…', run: () => act.addRemote() }];
}

export function remoteMenu(name: string): MenuItem[] {
  const all = wholeRemote(name);
  const hidden = repo.query.scope === 'all' && repo.query.hide.includes(all);
  return [
    { label: `Fetch from ${name}`, run: () => void repo.write('Fetch', 'fetch', { remote: name, prune: true }, `Fetched from ${name}.`) },
    { label: `Test the connection to ${name}`, run: () => void act.testRemote(name) },
    { label: `Edit ${name}…`, run: () => act.editRemote(name) },
    { label: `Remove ${name}…`, run: () => act.removeRemote(name), danger: true },
    sep,
    { label: 'Add a remote…', run: () => act.addRemote() },
    sep,
    { label: hidden ? 'Show its branches in the graph' : 'Hide its branches in the graph', run: () => repo.showRef(all, hidden) },
  ];
}

export function remoteBranchMenu(rb: RemoteBranch): MenuItem[] {
  return [
    { label: `Check out ${rb.full}`, run: () => act.checkoutRemote(rb) },
    ...shownItems(remoteRef(rb.full)),
    ...compareItems(remoteRef(rb.full), rb.full, rb.sha),
    branchOnMap(remoteRef(rb.full), rb.full),
    { label: `Merge ${rb.full} into ${current()}`, run: () => act.merge(rb.full) },
    { label: `Rebase ${current()} onto ${rb.full}`, run: () => act.rebaseOnto(rb.full) },
    { label: `Bring ${rb.full} to another branch…`, run: () => ex.bring(rb.full) },
    sep,
    { label: 'New branch from here…', run: () => act.newBranch(rb.full) },
    {
      label: 'Check out as a worktree…',
      run: () => act.checkoutWorktree(rb),
    },
    { label: `Delete ${rb.full} on ${rb.remote}…`, run: () => act.deleteRemoteBranches([rb]), danger: true },
    sep,
    { label: 'Copy name', run: () => void copy(rb.full, 'the branch name') },
  ];
}

export function tagMenu(t: Tag): MenuItem[] {
  return [
    { label: `Show ${t.name}`, run: () => repo.showCommit(t.sha) },
    { label: `Details of ${t.name}`, run: () => (repo.panel = { kind: 'tag', name: t.name }) },
    { label: `Check out ${t.name}`, run: () => act.checkoutCommit(t.sha) },
    ...shownItems(tagRef(t.name)),
    ...compareItems(tagRef(t.name), t.name, t.sha),
    { label: `Merge ${t.name} into ${current()}`, run: () => act.merge(t.name) },
    sep,
    { label: `Push ${t.name}…`, run: () => act.pushTags([t.name]) },
    { label: `Delete ${t.name}…`, run: () => act.deleteTags([t.name]), danger: true },
    sep,
    { label: 'Copy name', run: () => void copy(t.name, 'the tag name') },
  ];
}

/** Several rows of one kind picked in the sidebar: what can be done with
 * all of them, with how many of them that is. */
export function pickedMenu(rows: TreeNode[]): MenuItem[] {
  const list = rows.map((r) => r.data);
  const branches = list.flatMap((d) => (d.kind === 'branch' ? [d.branch] : []));
  const there = list.flatMap((d) => (d.kind === 'remote-branch' ? [d.branch] : []));
  const tags = list.flatMap((d) => (d.kind === 'tag' ? [d.tag.name] : []));
  const stashes = list.flatMap((d) => (d.kind === 'stash' ? [d.stash] : []));
  if (branches.length) {
    const forward = branches.filter(act.canFastForward);
    const here = branches.some((b) => b.current);
    return [
      { label: 'Show only their commits', run: () => repo.setQuery({ scope: 'refs', refs: branches.map((b) => b.name) }) },
      sep,
      { label: `Push ${plural(branches.length, 'branch', 'branches')}…`, run: () => act.pushBranches(branches) },
      {
        label: forward.length ? `Fast-forward ${plural(forward.length, 'branch', 'branches')}` : 'None can fast-forward',
        disabled: !forward.length,
        run: () => act.fastForwardAll(forward),
      },
      sep,
      {
        label: here ? 'Can’t delete the branch you’re on' : `Delete ${plural(branches.length, 'branch', 'branches')}…`,
        disabled: here,
        danger: true,
        run: () => act.deleteBranches(branches.map((b) => b.name)),
      },
    ];
  }
  if (there.length) {
    return [
      { label: 'Show only their commits', run: () => repo.setQuery({ scope: 'refs', refs: there.map((b) => b.full) }) },
      sep,
      { label: `Delete ${there.length} remote branches…`, run: () => act.deleteRemoteBranches(there), danger: true },
    ];
  }
  if (tags.length) {
    return [
      { label: `Push ${plural(tags.length, 'tag')}…`, run: () => act.pushTags(tags) },
      sep,
      { label: `Delete ${plural(tags.length, 'tag')}…`, run: () => act.deleteTags(tags), danger: true },
    ];
  }
  return [{ label: `Drop ${plural(stashes.length, 'stash', 'stashes')}…`, run: () => act.stashDrop(stashes), danger: true }];
}

export function stashMenu(s: Stash): MenuItem[] {
  return [
    { label: 'Show changes', run: () => showStash(s.index) },
    { label: 'Compare with the files on disk', run: () => showStash(s.index, true) },
    { label: 'Apply', run: () => act.stashApply(s.index, false) },
    { label: 'Pop (apply and drop)', run: () => act.stashApply(s.index, true) },
    { label: 'Rename…', run: () => ex.renameStash(s.index, s.message) },
    { label: 'Show on the map', run: () => void showOnMap({ from: 'stash', index: s.index }, `stash@{${s.index}}`, s.message) },
    ...patchItems({ from: 'stash', index: s.index }, [], patchName(s.message || `stash-${s.index}`)),
    sep,
    { label: 'Drop…', run: () => act.stashDrop([s]), danger: true },
  ];
}

export function showStash(index: number, onDisk = false): void {
  repo.mode = 'stash';
  repo.stash = index;
  repo.stashOnDisk = onDisk;
}

export function worktreeMenu(w: WorktreeRef): MenuItem[] {
  return [
    {
      label: w.current ? 'Shown now' : 'Show this worktree',
      disabled: w.current,
      run: () => app.openRepo(app.repo, w.main ? null : w.path),
    },
    ...openItems(w.path, null, true),
    { label: 'Copy path', run: () => void copy(w.path, 'the path') },
  ];
}

/** The Submodules section itself. */
export function submodulesMenu(): MenuItem[] {
  return [
    { label: 'Update all', run: () => void repo.write('Update submodules', 'submodule', { action: 'update', paths: [] }, 'Updated every submodule.') },
    { label: 'Take all URLs from .gitmodules', run: () => void repo.write('Sync submodules', 'submodule', { action: 'sync', paths: [] }, 'Every submodule has the URL in .gitmodules now.') },
  ];
}

export function submoduleMenu(m: Submodule): MenuItem[] {
  return [
    { label: 'Open as its own repo', run: () => void act.openSubmodule(m.path), disabled: m.state === 'uninitialized' },
    { label: 'Update', run: () => void repo.write('Update submodule', 'submodule', { action: 'update', paths: [m.path] }, `Updated ${m.path}.`) },
    { label: 'Initialise', run: () => void repo.write('Initialise submodule', 'submodule', { action: 'init', paths: [m.path] }, `Initialised ${m.path}.`) },
    { label: 'Take its URL from .gitmodules', run: () => void repo.write('Sync submodule', 'submodule', { action: 'sync', paths: [m.path] }, `${m.path} has the URL in .gitmodules now.`) },
    { label: 'Copy path', run: () => void copy(m.path, 'the path') },
  ];
}

export function commitMenu(c: LogCommit): MenuItem[] {
  const stash = repo.refs?.stashes.find((s) => s.sha === c.sha);
  if (stash) return stashMenu(stash);
  const picked = repo.picked.length > 1 && repo.picked.includes(c.sha) ? repo.picked.filter((s) => repo.stashAt(s) === null) : [c.sha];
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
  if (!many && c.parents.length > 1) {
    const folded = (c.collapsed ?? 0) > 0;
    const n = folded ? (c.collapsed ?? 0) : sideCount(repo.log?.commits ?? [], c.sha);
    if (n > 0) {
      items.push(
        {
          label: folded ? `Show the ${plural(n, 'commit')} merged here` : `Collapse the ${plural(n, 'commit')} merged here`,
          hint: 'Z',
          run: () => repo.toggleMerge(c.sha),
        },
        sep,
      );
    }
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
    items.push({ label: 'Edit from this commit on…', run: () => act.interactive(c.parents[0] ?? null) });
  }
  items.push(
    { label: many ? `Cherry-pick ${picked.length} commits onto ${current()}…` : `Cherry-pick onto ${current()}…`, run: () => act.cherryPick(picked) },
    { label: many ? `Revert ${picked.length} commits…` : 'Revert this commit…', run: () => act.revert(picked) },
  );
  if (!many) {
    items.push(
      { label: `Reset ${current()} to here…`, run: () => act.reset(c.sha), danger: true },
      sep,
      ...compareItems(c.sha, repo.nameOf(c.sha), c.sha),
      { label: 'Copy SHA', run: () => void copy(c.sha, 'the SHA') },
      { label: 'Copy subject', run: () => void copy(c.subject, 'the subject') },
      { label: 'Show on the map', run: () => void showOnMap({ from: 'commit', sha: c.sha }, `commit ${short(c.sha)}`, c.subject) },
      ...patchItems(...commitPatch(c.sha, c.subject)),
    );
    if (!bisecting) items.push({ label: 'Start bisecting', run: () => act.bisect('start') });
    items.push(...commandItems('commit', { sha: c.sha, branch: repo.state?.head.branch ?? null }));
  }
  return items;
}

/** A file in a commit, a stash or a compare; `diff` is what the list
 * shows, and `orig` where the file was before a rename. */
export function fileMenu(path: string, rev: string | null, diff: PatchOf | null = null, orig: string | null = null): MenuItem[] {
  const items: MenuItem[] = [
    { label: 'Blame', run: () => showBlame(path, rev) },
    { label: 'History of this file', run: () => showHistory(path) },
  ];
  if (rev) items.push({ label: `Reset the file to ${short(rev)}…`, run: () => act.resetFile(path, rev), danger: true });
  items.push(sep, ...openItems(path));
  if (rev) items.push({ label: 'Open in diff tool', run: () => ex.externalTool('diff', path, 'commit', rev) });
  items.push(...commandItems('file', { file: path, sha: rev }));
  if (diff) items.push(sep, ...patchItems(diff, withOrig(path, orig), patchName(baseName(path))));
  items.push(sep, { label: 'Copy path', run: () => void copy(path, 'the path') });
  return items;
}

/** A file in Local changes. */
export function changeMenu(path: string, side: 'work' | 'index', untracked: boolean, orig: string | null = null): MenuItem[] {
  const items: MenuItem[] =
    side === 'work'
      ? [
          { label: 'Stage', hint: 'S', run: () => void repo.write('Stage', 'stage', { paths: [path] }) },
          { label: untracked ? 'Delete…' : 'Discard changes…', hint: 'X', run: () => act.discard([path]), danger: true },
          { label: 'Stash this file…', run: () => act.stashPush([path]) },
        ]
      : [
          { label: 'Unstage', hint: 'U', run: () => void repo.write('Unstage', 'unstage', { paths: [path] }) },
          { label: 'Stash this file…', run: () => act.stashPush([path]) },
        ];
  if (untracked) {
    items.push({ label: 'Ignore…', run: () => act.ignore(path) }, { label: 'Add an ignore template…', run: () => void ex.addIgnoreTemplate() });
  }
  if (!untracked) items.push(sep, { label: 'Blame', run: () => showBlame(path, null) }, { label: 'History of this file', run: () => showHistory(path) });
  items.push(sep, ...openItems(path));
  if (!untracked) items.push({ label: 'Open in diff tool', run: () => ex.externalTool('diff', path, side) });
  items.push(...commandItems('file', { file: path }));
  items.push(sep, ...patchItems({ from: side }, withOrig(path, orig), patchName(baseName(path))), { label: 'Copy path', run: () => void copy(path, 'the path') });
  return items;
}

/** Several changed files, picked together. */
export function changesMenu(files: FileStatus[], side: 'work' | 'index'): MenuItem[] {
  const paths = files.map((f) => f.path);
  const n = plural(files.length, 'file');
  return [
    ...(side === 'work'
      ? [
          { label: `Stage ${n}`, hint: 'S', run: () => void repo.write(`Stage ${n}`, 'stage', { paths }) },
          { label: files.every((f) => f.index === '?') ? `Delete ${n}…` : `Discard changes in ${n}…`, hint: 'X', run: () => act.discard(paths), danger: true },
        ]
      : [{ label: `Unstage ${n}`, hint: 'U', run: () => void repo.write(`Unstage ${n}`, 'unstage', { paths }) }]),
    { label: `Stash ${n}…`, run: () => act.stashPush(paths) },
    sep,
    ...patchItems({ from: side }, files.flatMap((f) => withOrig(f.path, f.orig)), patchName(n)),
    { label: 'Copy paths', run: () => void copy(paths.join('\n'), 'the paths') },
  ];
}

const baseName = (path: string): string => path.slice(path.lastIndexOf('/') + 1);
/** A rename is a rename only with both names. */
const withOrig = (path: string, orig: string | null): string[] => (orig && orig !== path ? [orig, path] : [path]);

export function showBlame(path: string, rev: string | null): void {
  repo.path = path;
  repo.rev = rev;
  repo.mode = 'blame';
}

export function showHistory(path: string): void {
  repo.path = path;
  repo.lines = null;
  repo.mode = 'file';
}

/** The repo itself: open it elsewhere, its commands. */
export function repoMenu(): MenuItem[] {
  return [...openItems(null, null, true), ...commandItems('repo', { branch: repo.state?.head.branch ?? null, sha: repo.state?.head.sha ?? null })];
}

/** The toolbar's More menu: views and tools that don't need a button each. */
/** What the plus after the repo tabs offers. */
export function addRepoMenu(): MenuItem[] {
  return [
    { label: 'Clone a repo by its URL…', run: () => act.clone() },
    { label: `Clone from ${act.forgeHost('gh').name}…`, run: () => act.clone('gh') },
    { label: `Clone from ${act.forgeHost('glab').name}…`, run: () => act.clone('glab') },
    sep,
    { label: 'Create a repository…', run: () => ex.createRepo() },
  ];
}

export function toolbarMore(): MenuItem[] {
  const word = ex.prWord();
  const items: MenuItem[] = [
    { label: word === 'merge request' ? 'Merge requests' : 'Pull requests', run: () => ex.showPullRequests() },
    { label: `Create ${word}…`, run: () => ex.createPullRequest() },
    ...ex.reviewItems(),
    { label: 'Repository statistics', run: () => (repo.mode = 'stats') },
    sep,
    ...fetchItems(),
    sep,
    ...openItems(null, null, true),
    { label: 'Choose the editor…', run: () => void ex.chooseEditor() },
    sep,
    { label: 'Copy local changes as a patch', run: () => void copyPatch(LOCAL) },
    { label: 'Save local changes as a patch…', run: () => savePatch(LOCAL, [], localName()) },
    { label: 'Apply a patch file…', run: () => applyPatchFile() },
    { label: 'Apply the patch on the clipboard…', run: () => void applyPatchClipboard() },
  ];
  const cmds = ex.commandsFor('repo');
  if (cmds.length) items.push(sep, ...cmds.map((c) => ({ label: `${c.name}${c.confirm || c.inputs.length ? '…' : ''}`, run: () => ex.runCommand(c, { branch: repo.state?.head.branch ?? null, sha: repo.state?.head.sha ?? null }) })));
  const c = repo.commands;
  if (c && !c.repo_trusted && c.repo.length) items.push({ label: `Review this repo’s ${c.repo.length} commands…`, run: () => ex.trustCommands() });
  const problems = c?.errors.length ?? 0;
  items.push({ label: problems ? `Your own commands (${problems} to fix)…` : 'Your own commands…', run: () => ex.commandsHelp() });
  items.push(sep, ...flowMenu().map((i) => ('label' in i ? { ...i, label: i.label.startsWith('Set up') ? i.label : `Git Flow: ${i.label}` } : i)));
  if (repo.lfs && (repo.lfs.installed || repo.lfs.patterns.length)) items.push(...lfsMenu().map((i) => ('label' in i ? { ...i, label: `Git LFS: ${i.label}` } : i)));
  items.push(
    sep,
    { label: 'Clean up branches…', run: () => void ex.cleanUpBranches() },
    { label: 'Ignore files by a pattern…', run: () => act.ignore() },
    { label: 'Add an ignore template…', run: () => void ex.addIgnoreTemplate() },
    { label: 'Create a repository…', run: () => ex.createRepo() },
  );
  return items;
}
