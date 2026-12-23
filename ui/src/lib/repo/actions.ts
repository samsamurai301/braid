// Every git action the Repository view offers: the dialog it opens (with
// counts and branch names in the words) and the write it sends. The
// toolbar, the sidebar's menus, the commit list's menus, the keys and the
// palette all call these.

import { api } from '../api.ts';
import { app } from '../app.svelte.ts';
import { clone as cloneRepo, failure } from './api.ts';
import { NO_COLLAPSE } from './collapse.ts';
import type { Field, Values } from './dialogs.ts';
import * as ex from './extras.ts';
import { badPattern, matcher, suggestions } from './ignore.svelte.ts';
import { applyPatchClipboard, applyPatchFile, copyPatch, LOCAL, localName, savePatch } from './patches.ts';
import { predictor } from './predict.svelte.ts';
import { repo } from './store.svelte.ts';
import { badRefName, plural, pullLabel, pushLabel, refName, short } from './text.ts';
import type { WorkspaceInfo } from '../types.ts';
import type { Branch as RepoBranch, LogCommit, RemoteBranch as RepoRemoteBranch } from './types.ts';

const s = (v: Values, id: string): string => (typeof v[id] === 'string' ? (v[id] as string) : '');
const b = (v: Values, id: string): boolean => v[id] === true;

const current = (): string => repo.state?.head.branch ?? 'HEAD';
const remotes = (): string[] => repo.refs?.remotes.map((r) => r.name) ?? [];
const upstream = (): { remote: string; branch: string } | null => {
  const u = repo.state?.upstream?.name;
  if (!u) return null;
  const known = remotes().find((r) => u.startsWith(`${r}/`));
  if (!known) return null;
  return { remote: known, branch: u.slice(known.length + 1) };
};
const defaultRemote = (): string => upstream()?.remote ?? (remotes().includes('origin') ? 'origin' : (remotes()[0] ?? 'origin'));

const nameField = (id: string, label: string, value = ''): Field => ({
  kind: 'text',
  id,
  label,
  value,
  mono: true,
  transform: refName,
  validate: (v) => badRefName(v),
});

const revField = (id: string, label: string, value: string, help?: string): Field => ({
  kind: 'text',
  id,
  label,
  value,
  mono: true,
  help,
  list: [...(repo.refs?.branches.map((x) => x.name) ?? []), ...(repo.refs?.remotes.flatMap((r) => r.branches.map((x) => x.full)) ?? [])],
  validate: (v) => (v.trim() ? null : 'Name a branch, tag or commit.'),
});

// Remotes ---------------------------------------------------------------

export function fetch(remote?: string): void {
  const rs = remotes();
  if (!rs.length) {
    repo.say('This repo has no remotes. Add one first.');
    return;
  }
  repo.ask({
    title: 'Fetch',
    fields: [
      {
        kind: 'select',
        id: 'remote',
        label: 'From',
        value: remote ?? (rs.length > 1 ? '' : (rs[0] ?? '')),
        options: [...(rs.length > 1 ? [{ value: '', label: 'All remotes' }] : []), ...rs.map((r) => ({ value: r, label: r }))],
      },
      { kind: 'check', id: 'prune', label: 'Remove remote branches that are gone', value: true },
      { kind: 'check', id: 'tags', label: 'Fetch all tags', value: false },
    ],
    submit: (v) => (s(v, 'remote') ? `Fetch from ${s(v, 'remote')}` : 'Fetch from all remotes'),
    run: async (v) => {
      const from = s(v, 'remote');
      await repo.write('Fetch', 'fetch', { remote: from || null, prune: b(v, 'prune'), tags: b(v, 'tags') }, 'Fetched.');
    },
  });
}

export function pull(): void {
  const up = upstream();
  const behind = repo.state?.upstream?.behind ?? 0;
  if (!remotes().length) {
    repo.say('This repo has no remotes to pull from.');
    return;
  }
  repo.ask({
    title: 'Pull',
    fields: [
      { kind: 'select', id: 'remote', label: 'From', value: up?.remote ?? defaultRemote(), options: remotes().map((r) => ({ value: r, label: r })) },
      { kind: 'text', id: 'branch', label: 'Branch', value: up?.branch ?? current(), mono: true },
      { kind: 'check', id: 'rebase', label: 'Rebase instead of merge', value: false },
      { kind: 'check', id: 'autostash', label: 'Stash local changes first and reapply them', value: true },
    ],
    submit: (v) => pullLabel(behind, `${s(v, 'remote')}/${s(v, 'branch')}`),
    run: async (v) => {
      await repo.write(
        'Pull',
        'pull',
        { remote: s(v, 'remote'), branch: s(v, 'branch') || null, rebase: b(v, 'rebase'), autostash: b(v, 'autostash') },
        'Pulled.',
      );
    },
  });
}

export function push(branch?: string): void {
  const name = branch ?? repo.state?.head.branch ?? null;
  if (!name) {
    repo.say('You’re not on a branch. Create one to push.');
    return;
  }
  if (!remotes().length) {
    repo.say('This repo has no remotes. Add one to push.');
    return;
  }
  const isCurrent = name === repo.state?.head.branch;
  const up = isCurrent ? upstream() : null;
  const local = repo.refs?.branches.find((x) => x.name === name);
  const ahead = isCurrent ? (repo.state?.upstream?.ahead ?? 0) : (local?.ahead ?? 0);
  repo.ask({
    title: 'Push',
    fields: [
      { kind: 'select', id: 'remote', label: 'To', value: up?.remote ?? defaultRemote(), options: remotes().map((r) => ({ value: r, label: r })) },
      { kind: 'text', id: 'to', label: 'Remote branch', value: up?.branch ?? name, mono: true, validate: (v) => badRefName(v) },
      {
        kind: 'select',
        id: 'force',
        label: 'Force',
        value: 'no',
        options: [
          { value: 'no', label: 'Don’t force' },
          { value: 'lease', label: 'Force with lease (only if the remote is where you last saw it)' },
          { value: 'force', label: 'Force (replaces whatever the remote has)' },
        ],
      },
      {
        kind: 'note',
        id: 'warn',
        tone: 'crit',
        text: (v) =>
          v.force === 'force'
            ? 'Force push replaces the remote branch. Commits others pushed there are lost from it.'
            : v.force === 'lease'
              ? 'Force with lease rewrites the remote branch, but stops if someone pushed since your last fetch.'
              : '',
      },
      { kind: 'check', id: 'upstream', label: 'Track the remote branch', value: !up },
      { kind: 'check', id: 'tags', label: 'Push tags too', value: false },
    ],
    submit: (v) => pushLabel(ahead, `${s(v, 'remote')}/${s(v, 'to')}`),
    run: async (v) => {
      await repo.write(
        'Push',
        'push',
        {
          remote: s(v, 'remote'),
          branch: name,
          to: s(v, 'to') || name,
          force: s(v, 'force') || 'no',
          tags: b(v, 'tags'),
          set_upstream: b(v, 'upstream'),
        },
        `Pushed ${name} to ${s(v, 'remote')}/${s(v, 'to')}.`,
      );
    },
  });
}

export function addRemote(): void {
  repo.ask({
    title: 'Add a remote',
    fields: [
      nameField('name', 'Name', remotes().includes('origin') ? '' : 'origin'),
      { kind: 'text', id: 'url', label: 'URL', value: '', mono: true, validate: (v) => (v.trim() ? null : 'Give the remote’s URL.') },
    ],
    submit: (v) => (s(v, 'name') ? `Add ${s(v, 'name')}` : 'Add remote'),
    run: async (v) => {
      await repo.write('Add remote', 'remote/add', { name: s(v, 'name').trim(), url: s(v, 'url').trim() }, `Added ${s(v, 'name')}.`);
    },
  });
}

export function editRemote(name: string): void {
  const r = repo.refs?.remotes.find((x) => x.name === name);
  if (!r) return;
  repo.ask({
    title: `Edit ${name}`,
    fields: [
      nameField('new_name', 'Name', name),
      { kind: 'text', id: 'url', label: 'Fetch URL', value: r.fetch_url, mono: true },
      { kind: 'text', id: 'push_url', label: 'Push URL', value: r.push_url, mono: true, help: 'Leave it as the fetch URL unless pushes go elsewhere.' },
    ],
    submit: () => 'Save remote',
    run: async (v) => {
      const body: Record<string, string> = { name };
      if (s(v, 'new_name') && s(v, 'new_name') !== name) body.new_name = s(v, 'new_name');
      if (s(v, 'url') !== r.fetch_url) body.url = s(v, 'url');
      if (s(v, 'push_url') !== r.push_url) body.push_url = s(v, 'push_url');
      await repo.write('Edit remote', 'remote/edit', body, `Saved ${s(v, 'new_name') || name}.`);
    },
  });
}

export function removeRemote(name: string): void {
  const n = repo.refs?.remotes.find((x) => x.name === name)?.branches.length ?? 0;
  repo.confirm(
    `Remove ${name}`,
    `Remove the remote ${name}? Its ${plural(n, 'remote branch', 'remote branches')} disappear from this repo. Nothing changes on the server.`,
    `Remove ${name}`,
    () => repo.write('Remove remote', 'remote/remove', { name }, `Removed ${name}.`),
  );
}

export function clone(): void {
  const ws = app.workspace;
  repo.ask({
    title: 'Clone a repo',
    fields: [
      { kind: 'text', id: 'url', label: 'URL', value: '', mono: true, placeholder: 'https://… or git@…', validate: (v) => (v.trim() ? null : 'Give the URL to clone.') },
      { kind: 'text', id: 'into', label: 'Into folder', value: ws?.root ?? '', mono: true, validate: (v) => (v.trim() ? null : 'Pick a folder.') },
      { kind: 'text', id: 'name', label: 'Folder name', value: '', mono: true, placeholder: 'From the URL', help: 'Braid adds the clone to this workspace.' },
    ],
    submit: () => 'Clone',
    run: async (v) => {
      repo.busy = 'Clone';
      try {
        await cloneRepo({ url: s(v, 'url').trim(), into: s(v, 'into').trim(), name: s(v, 'name').trim() || undefined, ws: ws?.id });
        app.workspaces = await api<WorkspaceInfo[]>('/v1/workspaces');
        repo.say('Cloned. It’s in the repo tabs now.');
      } catch (e) {
        repo.problem = failure(e);
        return false;
      } finally {
        repo.busy = null;
      }
    },
  });
}

// Branches --------------------------------------------------------------

export function newBranch(at?: string): void {
  const start = at ?? repo.target ?? 'HEAD';
  repo.ask({
    title: 'New branch',
    fields: [
      nameField('name', 'Name'),
      revField('at', 'Start at', at ? repo.nameOf(start) : (repo.selected ? short(start) : current())),
      { kind: 'check', id: 'checkout', label: 'Check it out', value: true },
    ],
    submit: (v) => (b(v, 'checkout') ? 'Create and check out' : 'Create branch'),
    run: async (v) => {
      const name = s(v, 'name').trim();
      await repo.write('New branch', 'branch/create', { name, at: s(v, 'at').trim(), checkout: b(v, 'checkout') }, `Created ${name}.`);
    },
  });
}

export function renameBranch(from: string): void {
  repo.ask({
    title: `Rename ${from}`,
    fields: [nameField('to', 'New name', from)],
    submit: (v) => `Rename to ${s(v, 'to') || '…'}`,
    run: async (v) => {
      const to = s(v, 'to').trim();
      if (to === from) return;
      await repo.write('Rename branch', 'branch/rename', { from, to }, `Renamed ${from} to ${to}.`);
    },
  });
}

export function deleteBranches(names: string[]): void {
  if (!names.length) return;
  if (names.includes(repo.state?.head.branch ?? '')) {
    repo.say('You can’t delete the branch you’re on. Check out another one first.');
    return;
  }
  const what = names.length === 1 ? names[0] : plural(names.length, 'branch', 'branches');
  repo.confirm(
    names.length === 1 ? `Delete ${names[0]}` : `Delete ${what}`,
    `Delete ${what} from this repo? Remote branches stay. Braid can undo this.`,
    `Delete ${what}`,
    async () => {
      const r = await repo.write('Delete branch', 'branch/delete', { names, force: false }, `Deleted ${what}.`);
      if (!r && /not fully merged|not merged/i.test(repo.problem?.message ?? '')) {
        const why = repo.problem?.message ?? '';
        repo.problem = null;
        repo.confirm(
          'Delete unmerged work',
          `${why} Delete ${what} anyway? Its commits stay in the reflog for a while, and Braid can undo this.`,
          'Delete anyway',
          () => repo.write('Delete branch', 'branch/delete', { names, force: true }, `Deleted ${what}.`),
        );
      }
    },
  );
}

export function deleteRemoteBranch(rb: RepoRemoteBranch): void {
  repo.confirm(
    `Delete ${rb.full}`,
    `Delete ${rb.name} on ${rb.remote}? Everyone who uses ${rb.remote} loses the branch there. Your local branches stay.`,
    `Delete ${rb.full}`,
    () => repo.write('Delete remote branch', 'branch/delete', { names: [rb.name], remote: rb.remote, force: false }, `Deleted ${rb.full}.`),
  );
}

export function setUpstream(br: RepoBranch): void {
  const options = [
    { value: '', label: 'Don’t track a remote branch' },
    ...(repo.refs?.remotes.flatMap((r) => r.branches.map((x) => ({ value: x.full, label: x.full }))) ?? []),
  ];
  repo.ask({
    title: `Tracking for ${br.name}`,
    fields: [{ kind: 'select', id: 'upstream', label: 'Remote branch', value: br.upstream ?? '', options }],
    submit: (v) => (s(v, 'upstream') ? `Track ${s(v, 'upstream')}` : 'Stop tracking'),
    run: async (v) => {
      await repo.write('Set upstream', 'branch/upstream', { branch: br.name, upstream: s(v, 'upstream') || null }, 'Tracking saved.');
    },
  });
}

export function fastForward(br: RepoBranch): void {
  if (!br.upstream) {
    repo.say(`${br.name} tracks no remote branch to fast-forward to.`);
    return;
  }
  void repo.write(
    'Fast-forward',
    'branch/ff',
    { branch: br.name, to: br.upstream },
    `Fast-forwarded ${br.name} to ${br.upstream}.`,
  );
}

/** Checks out a branch by name; a remote branch gets a local branch that
 * tracks it, unless one of that name exists. */
export function checkoutBranch(name: string): void {
  if (name === repo.state?.head.branch) {
    repo.say(`You’re on ${name} already.`);
    return;
  }
  void repo.write('Check out', 'checkout', { rev: name }, `On ${name} now.`);
}

export function checkoutRemote(rb: RepoRemoteBranch): void {
  const local = repo.refs?.branches.find((x) => x.name === rb.name);
  if (local) {
    checkoutBranch(local.name);
    return;
  }
  void repo.write('Check out', 'checkout', { rev: rb.full, create: rb.name, track: true }, `On ${rb.name} now, tracking ${rb.full}.`);
}

export function checkoutCommit(sha: string): void {
  repo.confirm(
    `Check out ${short(sha)}`,
    `Check out ${short(sha)} without a branch? New commits won’t be on any branch until you create one.`,
    'Check out commit',
    () => repo.write('Check out', 'checkout', { rev: sha }, `HEAD is at ${short(sha)}, on no branch.`),
    false,
  );
}

// Tags ------------------------------------------------------------------

export function newTag(at?: string): void {
  const start = at ?? repo.target ?? 'HEAD';
  const rs = remotes();
  repo.ask({
    title: 'New tag',
    fields: [
      nameField('name', 'Name'),
      revField('at', 'On commit', at || repo.selected ? short(start) : current()),
      { kind: 'textarea', id: 'message', label: 'Message', value: '', rows: 3, help: 'With a message, the tag is annotated.' },
      { kind: 'check', id: 'sign', label: 'Sign the tag', value: false },
      ...(rs.length ? [{ kind: 'check', id: 'push', label: `Push it to ${defaultRemote()}`, value: false } as Field] : []),
    ],
    submit: (v) => (b(v, 'push') ? 'Create and push tag' : 'Create tag'),
    run: async (v) => {
      const name = s(v, 'name').trim();
      const message = s(v, 'message').trim();
      const r = await repo.write(
        'New tag',
        'tag/create',
        { name, at: s(v, 'at').trim(), message: message || null, sign: b(v, 'sign') },
        `Tagged ${name}.`,
      );
      if (r && b(v, 'push')) pushTag(name, true);
    },
  });
}

export function pushTag(name: string, now = false): void {
  const run = (): Promise<unknown> =>
    repo.write('Push tag', 'push', { remote: defaultRemote(), branch: `refs/tags/${name}`, to: `refs/tags/${name}`, force: 'no' }, `Pushed ${name} to ${defaultRemote()}.`);
  if (now) void run();
  else repo.confirm(`Push ${name}`, `Push the tag ${name} to ${defaultRemote()}?`, `Push ${name}`, run, false);
}

export function deleteTags(names: string[]): void {
  if (!names.length) return;
  const what = names.length === 1 ? names[0] : plural(names.length, 'tag');
  const rs = remotes();
  repo.ask({
    title: `Delete ${what}`,
    fields: [
      { kind: 'note', id: 'why', text: `Delete ${what} from this repo?` },
      ...(rs.length ? [{ kind: 'check', id: 'remote', label: `Also delete on ${defaultRemote()}`, value: false } as Field] : []),
    ],
    submit: () => `Delete ${what}`,
    danger: true,
    run: async (v) => {
      await repo.write('Delete tag', 'tag/delete', { names, remote: b(v, 'remote') ? defaultRemote() : null }, `Deleted ${what}.`);
    },
  });
}

// History ---------------------------------------------------------------

export function merge(rev?: string): void {
  const into = current();
  predictor.reset();
  repo.ask({
    title: `Merge into ${into}`,
    fields: [
      revField('rev', 'Merge', rev ?? (repo.selected ? repo.nameOf(repo.selected) : '')),
      {
        kind: 'select',
        id: 'ff',
        label: 'Fast-forward',
        value: 'auto',
        options: [
          { value: 'auto', label: 'When possible' },
          { value: 'no', label: 'Never: always make a merge commit' },
          { value: 'only', label: 'Only: refuse if a merge commit is needed' },
        ],
      },
      { kind: 'check', id: 'squash', label: 'Squash into one set of staged changes', value: false },
      { kind: 'check', id: 'no_commit', label: 'Stop before committing', value: false },
      { kind: 'textarea', id: 'message', label: 'Message', value: '', rows: 2, help: 'Leave empty for git’s own message.' },
      { kind: 'note', id: 'predict', text: (v) => predictor.note('merge', s(v, 'rev'), into), tone: () => predictor.tone },
    ],
    submit: (v) => `Merge ${s(v, 'rev') || '…'} into ${into}`,
    run: async (v) => {
      await repo.write(
        'Merge',
        'merge',
        {
          rev: s(v, 'rev').trim(),
          ff: s(v, 'ff') || 'auto',
          squash: b(v, 'squash'),
          no_commit: b(v, 'no_commit'),
          message: s(v, 'message').trim() || null,
        },
        `Merged ${s(v, 'rev')} into ${into}.`,
      );
    },
  });
}

export function rebaseOnto(onto?: string): void {
  const branch = current();
  repo.ask({
    title: `Rebase ${branch}`,
    fields: [
      revField('onto', 'Onto', onto ?? (repo.selected ? repo.nameOf(repo.selected) : (upstream() ? `${upstream()?.remote}/${upstream()?.branch}` : ''))),
      { kind: 'check', id: 'interactive', label: 'Choose what happens to each commit first', value: false },
      { kind: 'check', id: 'autostash', label: 'Stash local changes first and reapply them', value: true },
      { kind: 'check', id: 'update_refs', label: 'Move branches that point into the rebased commits too', value: false },
    ],
    submit: (v) => (b(v, 'interactive') ? 'Plan the rebase' : `Rebase ${branch} onto ${s(v, 'onto') || '…'}`),
    run: async (v) => {
      const target = s(v, 'onto').trim();
      if (b(v, 'interactive')) {
        repo.rebase = { onto: target, label: target };
        return;
      }
      await repo.write(
        'Rebase',
        'rebase',
        { onto: target, autostash: b(v, 'autostash'), update_refs: b(v, 'update_refs') },
        `Rebased ${branch} onto ${target}.`,
      );
    },
  });
}

/** Interactive rebase of the commits after `onto`. */
export function interactive(onto: string, label?: string): void {
  if (repo.state?.op) {
    repo.say('Finish or abort the operation in progress first.');
    return;
  }
  repo.rebase = { onto, label: label ?? short(onto) };
}

function mainlineField(commits: LogCommit[]): Field[] {
  const merges = commits.filter((c) => c.parents.length > 1);
  if (!merges.length) return [];
  const most = Math.max(...merges.map((c) => c.parents.length));
  return [
    {
      kind: 'select',
      id: 'mainline',
      label: 'For merge commits, keep the side of',
      value: '1',
      options: Array.from({ length: most }, (_, i) => ({ value: String(i + 1), label: i === 0 ? 'Parent 1 (the branch merged into)' : `Parent ${i + 1}` })),
    },
  ];
}

/** A conflict prediction for one commit; several are applied one after
 * another, which merge-tree can't foresee, so they get none. */
function predictField(op: 'cherry-pick' | 'revert', shas: string[]): Field[] {
  predictor.reset();
  const only = shas.length === 1 ? shas[0] : undefined;
  if (!only) return [];
  return [{ kind: 'note', id: 'predict', text: () => predictor.note(op, only, current()), tone: () => predictor.tone }];
}

/** Commits oldest first (lowest in the list first), as git applies them. */
export function oldestFirst(shas: string[]): string[] {
  const order = new Map((repo.log?.commits ?? []).map((c, i) => [c.sha, i]));
  return [...shas].sort((a, b) => (order.get(b) ?? 0) - (order.get(a) ?? 0));
}

function commitsFor(shas: string[]): LogCommit[] {
  return shas.map((sha) => repo.log?.commits.find((c) => c.sha === sha)).filter((c): c is LogCommit => !!c);
}

export function cherryPick(picked: string[]): void {
  if (!picked.length) return;
  const shas = oldestFirst(picked);
  const commits = commitsFor(shas);
  const what = shas.length === 1 ? short(shas[0]) : plural(shas.length, 'commit');
  repo.ask({
    title: `Cherry-pick ${what}`,
    fields: [
      ...mainlineField(commits),
      { kind: 'check', id: 'x', label: 'Note the original commit in the message (-x)', value: false },
      { kind: 'check', id: 'no_commit', label: 'Apply the changes without committing', value: false },
      ...predictField('cherry-pick', shas),
    ],
    submit: () => `Cherry-pick ${what} onto ${current()}`,
    run: async (v) => {
      await repo.write(
        'Cherry-pick',
        'cherry-pick',
        { shas, x: b(v, 'x'), no_commit: b(v, 'no_commit'), mainline: s(v, 'mainline') ? Number(s(v, 'mainline')) : null },
        `Cherry-picked ${what}.`,
      );
    },
  });
}

export function revert(picked: string[]): void {
  if (!picked.length) return;
  const shas = oldestFirst(picked);
  const commits = commitsFor(shas);
  const what = shas.length === 1 ? short(shas[0]) : plural(shas.length, 'commit');
  repo.ask({
    title: `Revert ${what}`,
    fields: [
      ...mainlineField(commits),
      { kind: 'check', id: 'no_commit', label: 'Undo the changes without committing', value: false },
      ...predictField('revert', shas),
    ],
    submit: () => `Revert ${what}`,
    run: async (v) => {
      await repo.write(
        'Revert',
        'revert',
        { shas, no_commit: b(v, 'no_commit'), mainline: s(v, 'mainline') ? Number(s(v, 'mainline')) : null },
        `Reverted ${what}.`,
      );
    },
  });
}

export function reset(to: string): void {
  const branch = current();
  const changed = repo.files.length;
  repo.ask({
    title: `Reset ${branch} to ${short(to)}`,
    fields: [
      {
        kind: 'select',
        id: 'mode',
        label: 'Keep',
        value: 'mixed',
        options: [
          { value: 'soft', label: 'Soft: keep changes, staged' },
          { value: 'mixed', label: 'Mixed: keep changes, unstaged' },
          { value: 'hard', label: 'Hard: discard every change' },
        ],
      },
      {
        kind: 'note',
        id: 'warn',
        tone: 'crit',
        text: (v) =>
          v.mode === 'hard'
            ? `A hard reset discards changes in ${plural(changed, 'file')} as well as the commits after ${short(to)}. Braid can undo the branch move; uncommitted changes go.`
            : '',
      },
    ],
    submit: (v) => `Reset ${branch} (${s(v, 'mode') || 'mixed'})`,
    danger: true,
    run: async (v) => {
      await repo.write('Reset', 'reset', { to, mode: s(v, 'mode') || 'mixed' }, `${branch} is at ${short(to)} now.`);
    },
  });
}

export function resetFile(path: string, rev: string): void {
  repo.confirm(
    `Reset ${path}`,
    `Replace ${path} with its version at ${short(rev)}? Changes to it since are discarded; Braid keeps a copy you can undo.`,
    `Reset to ${short(rev)}`,
    () => repo.write('Reset file', 'reset-file', { path, rev }, `${path} is as it was at ${short(rev)}.`),
  );
}

// Stashes ---------------------------------------------------------------

export function stashPush(paths?: string[]): void {
  const n = paths?.length ?? repo.files.length;
  if (!n) {
    repo.say('Nothing to stash: there are no changes.');
    return;
  }
  const both = !!paths && repo.files.some((f) => paths.includes(f.path) && !'.?'.includes(f.index) && f.work !== '.');
  repo.ask({
    title: paths ? `Stash ${plural(n, 'file')}` : 'Stash changes',
    fields: [
      { kind: 'text', id: 'message', label: 'Message', value: '', placeholder: 'What these changes are' },
      ...(paths ? [] : [{ kind: 'check', id: 'untracked', label: 'Include new files', value: true } as const]),
      { kind: 'check', id: 'keep_index', label: 'Keep staged changes in place', value: false },
      ...(both ? [{ kind: 'note', id: 'both', text: 'Their staged and unstaged changes both go in the stash.' } as const] : []),
    ],
    submit: () => (paths ? `Stash ${plural(n, 'file')}` : `Stash changes in ${plural(n, 'file')}`),
    run: async (v) => {
      await repo.write(
        'Stash',
        'stash/push',
        { message: s(v, 'message').trim() || null, paths: paths ?? null, untracked: !!paths || b(v, 'untracked'), keep_index: b(v, 'keep_index') },
        'Stashed.',
      );
    },
  });
}

export function stashApply(index: number, pop: boolean): void {
  repo.ask({
    title: pop ? 'Pop stash' : 'Apply stash',
    fields: [{ kind: 'check', id: 'reinstate', label: 'Restore what was staged as staged', value: true }],
    submit: () => (pop ? `Pop stash@{${index}}` : `Apply stash@{${index}}`),
    run: async (v) => {
      await repo.write(pop ? 'Pop stash' : 'Apply stash', 'stash/apply', { index, pop, reinstate_index: b(v, 'reinstate') }, pop ? 'Popped the stash.' : 'Applied the stash.');
    },
  });
}

export function stashDrop(indexes: number[]): void {
  const what = indexes.length === 1 ? `stash@{${indexes[0]}}` : plural(indexes.length, 'stash', 'stashes');
  repo.confirm(`Drop ${what}`, `Drop ${what}? Its changes are gone unless Braid can undo it.`, `Drop ${what}`, () =>
    repo.write('Drop stash', 'stash/drop', { indexes }, `Dropped ${what}.`),
  );
}

// Working copy ----------------------------------------------------------

export function discard(paths: string[], lines?: number): void {
  if (!paths.length) return;
  const untracked = repo.files.filter((f) => paths.includes(f.path) && f.index === '?').length;
  const what = lines !== undefined && paths.length === 1 ? `${plural(lines, 'changed line')} in ${paths[0]}` : plural(paths.length, 'file');
  const extra = untracked ? ` ${plural(untracked, 'new file is', 'new files are')} deleted.` : '';
  repo.confirm(
    'Discard changes',
    `Discard ${what}?${extra} Braid keeps a copy, so you can undo it.`,
    `Discard ${what}`,
    () => repo.write('Discard', 'discard', { paths }, `Discarded ${what}.`),
  );
}

function discardAll(): void {
  const paths = repo.files.filter((f) => !f.conflict && f.work !== '.').map((f) => f.path);
  if (paths.length) discard(paths);
  else repo.say('Nothing to discard: there are no unstaged changes.');
}

/** Compares any two revisions, asked by name. */
export function compareTwo(): void {
  repo.ask({
    title: 'Compare',
    fields: [
      revField('from', 'From', repo.selected ? repo.nameOf(repo.selected) : ''),
      revField('to', 'To', current(), 'The diff reads from the first to the second.'),
    ],
    submit: (v) => `Compare ${s(v, 'from').trim() || '…'} with ${s(v, 'to').trim() || '…'}`,
    run: async (v) => {
      await repo.compareBoth(s(v, 'from').trim(), s(v, 'to').trim());
    },
  });
}

/** Ignores by a pattern, starting from a file when there is one. */
export function ignore(path: string | null = null): void {
  const picks = path === null ? [] : suggestions(path);
  matcher.reset();
  repo.ask({
    title: path === null ? 'Ignore files' : `Ignore ${path}`,
    fields: [
      {
        kind: 'text',
        id: 'pattern',
        label: 'Pattern',
        value: picks[0]?.value ?? '',
        placeholder: '*.log',
        mono: true,
        picks,
        validate: badPattern,
        help: 'As in .gitignore: * is anything in a name, ** any folders, / at the start the top of the repo, / at the end a folder, ! brings files back.',
      },
      {
        kind: 'select',
        id: 'where',
        label: 'In',
        value: 'gitignore',
        options: [
          { value: 'gitignore', label: '.gitignore (shared with everyone)' },
          { value: 'exclude', label: '.git/info/exclude (only here)' },
        ],
      },
      { kind: 'note', id: 'match', text: (v) => matcher.note(s(v, 'pattern')), tone: () => matcher.tone },
      { kind: 'code', id: 'files', label: 'New files it matches', text: () => matcher.files },
    ],
    submit: (v) => `Ignore ${s(v, 'pattern').trim() || '…'}`,
    run: async (v) => {
      const pattern = s(v, 'pattern').trimStart();
      await repo.write('Ignore', 'ignore', { pattern, where: s(v, 'where') }, `Ignoring ${pattern.trim()}.`);
    },
  });
}

// Operations ------------------------------------------------------------

export function op(action: 'continue' | 'skip' | 'abort'): void {
  const kind = repo.state?.op?.kind;
  if (!kind) return;
  const name = kind === 'cherry-pick' ? 'cherry-pick' : kind;
  if (action === 'abort') {
    repo.confirm(
      `Abort the ${name}`,
      `Abort the ${name}? ${repo.state?.head.branch ?? 'HEAD'} goes back to where it was before it started, and conflict resolutions so far are lost.`,
      `Abort the ${name}`,
      () => repo.write('Abort', 'op', { action }, `Aborted the ${name}.`),
    );
    return;
  }
  if (action === 'continue' && repo.state?.counts.conflicted) {
    repo.say('Resolve every conflict first, then continue.');
    return;
  }
  void repo.write(action === 'continue' ? 'Continue' : 'Skip', 'op', { action }, action === 'continue' ? 'Continued.' : 'Skipped that commit.');
}

export function bisect(action: 'start' | 'good' | 'bad' | 'skip' | 'reset', rev?: string): void {
  const words = { start: 'Started bisecting.', good: 'Marked good.', bad: 'Marked bad.', skip: 'Skipped.', reset: 'Stopped bisecting.' };
  void repo.write('Bisect', 'bisect', { action, rev: rev ?? null }, words[action]);
}

// The list for the palette ----------------------------------------------

export interface RepoAction {
  id: string;
  label: string;
  detail?: string;
  hint?: string;
  run(): void;
}

/** Every action that makes sense now and names nothing, for the palette. */
export function fixedActions(): RepoAction[] {
  const st = repo.state;
  const up = st?.upstream;
  const list: RepoAction[] = [
    { id: 'g:changes', label: 'Show local changes', hint: 'g c', run: () => (repo.mode = 'changes') },
    { id: 'g:history', label: 'Show all commits', hint: 'g h', run: () => (repo.mode = 'history') },
    { id: 'g:map', label: 'Back to the map', hint: 'g m', run: () => app.openMap() },
    { id: 'g:fetch', label: 'Fetch', hint: 'F', run: () => fetch() },
    { id: 'g:pull', label: pullLabel(up?.behind ?? 0, up?.name ?? null), hint: 'L', run: () => pull() },
    { id: 'g:push', label: pushLabel(up?.ahead ?? 0, up?.name ?? null), hint: 'P', run: () => push() },
    { id: 'g:commit', label: 'Write the commit message', hint: 'C', run: () => focusMessage() },
    { id: 'g:branch', label: 'New branch', hint: 'B', run: () => newBranch() },
    { id: 'g:tag', label: 'New tag', hint: 'T', run: () => newTag() },
    { id: 'g:merge', label: `Merge into ${current()}`, hint: 'M', run: () => merge() },
    { id: 'g:rebase', label: `Rebase ${current()} onto…`, hint: 'R', run: () => rebaseOnto() },
    { id: 'g:stage-all', label: 'Stage every change', run: () => void repo.write('Stage all', 'stage', { paths: [], all: true }) },
    { id: 'g:unstage-all', label: 'Unstage every change', run: () => void repo.write('Unstage all', 'unstage', { paths: [], all: true }) },
    { id: 'g:discard-all', label: 'Discard every unstaged change', run: () => discardAll() },
    { id: 'g:stash', label: 'Stash changes', run: () => stashPush() },
    { id: 'g:compare', label: 'Compare two branches, tags or commits', run: () => compareTwo() },
    { id: 'g:undo', label: 'Undo the last git action', hint: '⌘Z', run: () => void repo.undo() },
    { id: 'g:activity', label: 'Show git activity', run: () => (repo.activityOpen = true) },
    { id: 'g:reflog', label: 'Show the reflog', run: () => (repo.mode = 'reflog') },
    { id: 'g:remote', label: 'Add a remote', run: () => addRemote() },
    { id: 'g:clone', label: 'Clone a repo into this workspace', run: () => clone() },
    {
      id: 'g:scope',
      label: repo.query.scope === 'head' ? 'Show every branch' : 'Show only the current branch',
      run: () => repo.setQuery({ scope: repo.query.scope === 'head' ? 'all' : 'head', refs: [] }),
    },
    {
      id: 'g:refs',
      label: 'Choose the branches in the graph',
      run: () => {
        repo.mode = 'history';
        repo.choosing = true;
      },
    },
    {
      id: 'g:first',
      label: repo.query.first_parent ? 'Show every parent' : 'Show first parents only',
      run: () => repo.setQuery({ first_parent: !repo.query.first_parent }),
    },
    ...(repo.collapse.all
      ? []
      : [{ id: 'g:collapse-all', label: 'Collapse all merges', run: () => repo.setCollapse({ all: true, shas: [] }) }]),
    ...(repo.collapse.all || repo.collapse.shas.length
      ? [{ id: 'g:expand-all', label: 'Expand all merges', run: () => repo.setCollapse(NO_COLLAPSE) }]
      : []),
    {
      id: 'g:lost',
      label: repo.query.reflog ? 'Hide lost commits' : 'Show lost commits (reflog)',
      run: () => repo.setQuery({ reflog: !repo.query.reflog }),
    },
    { id: 'g:bisect', label: st?.op?.kind === 'bisect' ? 'Stop bisecting' : 'Start bisecting', run: () => bisect(st?.op?.kind === 'bisect' ? 'reset' : 'start') },
    ...moreActions(),
  ];
  if (st?.op && st.op.kind !== 'bisect') {
    list.unshift(
      { id: 'g:continue', label: `Continue the ${st.op.kind}`, run: () => op('continue') },
      { id: 'g:abort', label: `Abort the ${st.op.kind}`, run: () => op('abort') },
    );
    if (st.op.kind !== 'merge') list.splice(1, 0, { id: 'g:skip', label: 'Skip this commit', run: () => op('skip') });
  }
  return list;
}

/** What the palette lists before anything is typed: those, and every
 * branch and tag to go to. */
export function actionList(): RepoAction[] {
  const list = fixedActions();
  for (const br of repo.refs?.branches ?? []) {
    if (br.current) continue;
    list.push({ id: `g:co:${br.name}`, label: `Check out ${br.name}`, detail: br.subject, run: () => checkoutBranch(br.name) });
  }
  for (const r of repo.refs?.remotes ?? []) {
    for (const rb of r.branches) {
      if (repo.refs?.branches.some((x) => x.name === rb.name)) continue;
      list.push({ id: `g:cor:${rb.full}`, label: `Check out ${rb.full}`, detail: 'Makes a local branch that tracks it', run: () => checkoutRemote(rb) });
    }
  }
  for (const t of repo.refs?.tags ?? []) {
    list.push({ id: `g:tag:${t.name}`, label: `Show tag ${t.name}`, run: () => repo.showCommit(t.sha) });
  }
  return list;
}

/** G6 and G7: pull requests, AI, statistics, open in, commands, Git Flow,
 * LFS and housekeeping, for the palette. */
function moreActions(): RepoAction[] {
  const word = ex.prWord();
  const out: RepoAction[] = [
    { id: 'g:prs', label: word === 'merge request' ? 'Show merge requests' : 'Show pull requests', run: () => ex.showPullRequests() },
    { id: 'g:pr-new', label: `Create a ${word}`, run: () => ex.createPullRequest() },
    { id: 'g:stats', label: 'Repository statistics', run: () => (repo.mode = 'stats') },
    { id: 'g:open-editor', label: 'Open the repo in the editor', run: () => void ex.openIn('editor') },
    { id: 'g:editor', label: 'Choose the editor', detail: 'What “Open in editor” uses', run: () => void ex.chooseEditor() },
    { id: 'g:open-terminal', label: 'Open the repo in a terminal', run: () => void ex.openIn('terminal') },
    { id: 'g:open-files', label: `Show the repo in ${ex.filesName()}`, run: () => void ex.openIn('files') },
    { id: 'g:patch-copy', label: 'Copy local changes as a patch', run: () => void copyPatch(LOCAL) },
    { id: 'g:patch-save', label: 'Save local changes as a patch', run: () => savePatch(LOCAL, [], localName()) },
    { id: 'g:patch-apply', label: 'Apply a patch file', detail: 'Checked before anything changes', run: () => applyPatchFile() },
    { id: 'g:patch-paste', label: 'Apply the patch on the clipboard', detail: 'Checked before anything changes', run: () => void applyPatchClipboard() },
    { id: 'g:cleanup', label: 'Clean up branches', detail: 'Merged branches, and ones whose upstream is gone', run: () => void ex.cleanUpBranches() },
    { id: 'g:init', label: 'Create a repository', run: () => ex.createRepo() },
    { id: 'g:ignore', label: 'Ignore files by a pattern', detail: 'Shows what it matches first', run: () => ignore() },
    { id: 'g:ignore-template', label: 'Add an ignore template', detail: 'Node, Rust, macOS and more', run: () => void ex.addIgnoreTemplate() },
    { id: 'g:commands-help', label: 'Add your own commands', run: () => ex.commandsHelp() },
  ];
  for (const a of ex.installedAgents()) {
    out.push({ id: `g:review:${a.id}`, label: `Review ${current()} with ${a.name}`, detail: 'Runs on your machine with your own account', run: () => void ex.aiReview(a.id) });
  }
  for (const c of ex.commandsFor('repo')) {
    out.push({ id: `g:cmd:${c.source}:${c.id}`, label: c.name, detail: c.run ?? c.url ?? undefined, run: () => ex.runCommand(c, { branch: repo.state?.head.branch ?? null, sha: repo.state?.head.sha ?? null }) });
  }
  const cm = repo.commands;
  if (cm && !cm.repo_trusted && cm.repo.length) {
    out.push({ id: 'g:trust', label: `Review this repo’s ${plural(cm.repo.length, 'command')}`, run: () => ex.trustCommands() });
  }
  const f = repo.flow;
  if (f?.initialized) {
    out.push(
      { id: 'g:flow-feature', label: 'Git Flow: start a feature', run: () => ex.flowStart('feature') },
      { id: 'g:flow-release', label: 'Git Flow: start a release', run: () => ex.flowStart('release') },
      { id: 'g:flow-hotfix', label: 'Git Flow: start a hotfix', run: () => ex.flowStart('hotfix') },
    );
    for (const a of f.active) out.push({ id: `g:flow-finish:${a.branch}`, label: `Git Flow: finish ${a.branch}`, run: () => ex.flowFinish(a.kind, a.name) });
  } else if (f) {
    out.push({ id: 'g:flow-init', label: 'Set up Git Flow', run: () => ex.flowInit() });
  }
  const l = repo.lfs;
  if (l?.installed) {
    out.push(
      { id: 'g:lfs-track', label: 'Git LFS: track files with LFS', run: () => ex.lfsTrack() },
      { id: 'g:lfs-pull', label: 'Git LFS: download LFS files', run: () => ex.lfsPull() },
      { id: 'g:lfs-locks', label: 'Git LFS: show locks', run: () => ex.lfsShowLocks() },
      { id: 'g:lfs-prune', label: 'Git LFS: prune old LFS files', run: () => ex.lfsPrune() },
    );
  } else if (l?.patterns.length) {
    out.push({ id: 'g:lfs-install', label: 'Set up Git LFS', run: () => ex.lfsInstall() });
  }
  return out;
}

/** Puts focus in the commit message, from anywhere. */
export function focusMessage(): void {
  repo.mode = 'changes';
  queueMicrotask(() => document.getElementById('commit-subject')?.focus());
  setTimeout(() => document.getElementById('commit-subject')?.focus(), 50);
}
