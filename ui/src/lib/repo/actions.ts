// Every git action the Repository view offers: the dialog it opens (with
// counts and branch names in the words) and the write it sends. The
// toolbar, the sidebar's menus, the commit list's menus, the keys and the
// palette all call these.

import { api } from '../api.ts';
import { app } from '../app.svelte.ts';
import { clone as cloneRepo, failure, fetchAll as fetchEvery, forgeRepos, gitSettings, setGitSettings, type ForgeCli } from './api.ts';
import { NO_COLLAPSE } from './collapse.ts';
import type { Field, Tried, Values } from './dialogs.ts';
import * as ex from './extras.ts';
import { badPattern, matcher, suggestions } from './ignore.svelte.ts';
import { applyPatchClipboard, applyPatchFile, copyPatch, LOCAL, localName, savePatch } from './patches.ts';
import { predictor } from './predict.svelte.ts';
import { repo } from './store.svelte.ts';
import { pushCheck } from './submodules.svelte.ts';
import { abortText, badRefName, plural, pullLabel, pushLabel, refName, short } from './text.ts';
import { basename } from './tree.ts';
import type { WorkspaceInfo } from '../types.ts';
import { slug } from '../worktrees.ts';
import type { Branch as RepoBranch, ForgeRepo, LogCommit, RemoteBranch as RepoRemoteBranch, Stash } from './types.ts';

const s = (v: Values, id: string): string => (typeof v[id] === 'string' ? (v[id] as string) : '');
const b = (v: Values, id: string): boolean => v[id] === true;

const current = (): string => repo.state?.head.branch ?? 'HEAD';
/** The commit picked in the list, as what a dialog starts from. The one the
 * person is on is no pick: a repo opens there, and nobody merges a branch
 * into itself. */
const pickedCommit = (): string | null => (repo.selected === repo.state?.head.sha ? null : repo.selected);
const pickedName = (): string => {
  const sha = pickedCommit();
  return sha ? repo.nameOf(sha) : '';
};
const remotes = (): string[] => repo.refs?.remotes.map((r) => r.name) ?? [];
/** `fork/feat/x` as its remote and the branch there; null when it isn't on
 * a remote (a branch can track another one here). A remote's own name may
 * hold a slash, so the longest that fits is the one. */
const onRemote = (full: string | null | undefined): { remote: string; branch: string } | null => {
  const known = remotes()
    .filter((r) => full?.startsWith(`${r}/`))
    .sort((a, b) => b.length - a.length)[0];
  return full && known ? { remote: known, branch: full.slice(known.length + 1) } : null;
};
const upstream = (): { remote: string; branch: string } | null => onRemote(repo.state?.upstream?.name);
const defaultRemote = (): string => upstream()?.remote ?? (remotes().includes('origin') ? 'origin' : (remotes()[0] ?? 'origin'));

const nameField = (id: string, label: string, value = '', wrong: (v: string) => string | null = badRefName): Field => ({
  kind: 'text',
  id,
  label,
  value,
  mono: true,
  transform: refName,
  validate: (v) => wrong(v),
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

/** Fetches every repo of the workspace that has a remote. */
export async function fetchAll(): Promise<void> {
  const ws = app.ws;
  if (!ws) return;
  const r = await repo.run('Fetch all repos', (id) => fetchEvery(ws, true, id));
  if (!r) return;
  const n = r.without_remotes.length;
  const rest = n ? ` ${plural(n, 'repo')} ${n === 1 ? 'has' : 'have'} no remote.` : '';
  if (r.failed.length) {
    const of = r.fetched.length + r.failed.length;
    repo.problem = {
      message: `Fetched ${r.fetched.length} of ${plural(of, 'repo')}. ${r.failed.length === 1 ? `${r.failed[0]?.repo} failed: ${r.failed[0]?.error}` : `${r.failed.map((f) => f.repo).join(', ')} failed.`}`,
      output: r.failed.map((f) => `${f.repo}: ${f.error}`).join('\n'),
    };
  } else if (r.fetched.length) repo.say(`Fetched ${plural(r.fetched.length, 'repo')}.${rest}`);
  else repo.say('No repo in this workspace has a remote.');
}

const OFTEN = [5, 15, 30, 60];
const everyText = (minutes: number): string => (minutes === 60 ? 'Every hour' : minutes === 1 ? 'Every minute' : `Every ${minutes} minutes`);

/** Whether braidd fetches by itself, and how often. */
export async function autoFetch(): Promise<void> {
  let now: number | null;
  try {
    now = (await gitSettings()).fetch_every;
  } catch (e) {
    repo.problem = failure(e);
    return;
  }
  // One set by hand in the file stays a choice.
  const choices = now && !OFTEN.includes(now) ? [...OFTEN, now].sort((x, y) => x - y) : OFTEN;
  repo.ask({
    title: 'Fetch in the background',
    fields: [
      {
        kind: 'select',
        id: 'every',
        label: 'Fetch every repo',
        value: String(now ?? 0),
        options: [{ value: '0', label: 'Never' }, ...choices.map((m) => ({ value: String(m), label: everyText(m) }))],
      },
      {
        kind: 'note',
        id: 'what',
        text: (v) =>
          s(v, 'every') === '0'
            ? 'Braid contacts your remotes only when you ask it to.'
            : 'While Braid runs, it fetches all remotes of every repo in all your workspaces. It never asks for a password and never changes your branches or files. Each fetch shows in the activity panel, also when it fails.',
      },
    ],
    submit: (v) => (s(v, 'every') === '0' ? 'Never fetch in the background' : `Fetch ${everyText(Number(s(v, 'every'))).toLowerCase()}`),
    run: async (v) => {
      try {
        const every = (await setGitSettings({ fetch_every: Number(s(v, 'every')) || null })).fetch_every;
        repo.say(every ? `Braid fetches every repo ${everyText(every).toLowerCase()} now.` : 'Braid doesn’t fetch in the background now.');
      } catch (e) {
        repo.problem = failure(e);
        return false;
      }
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
  const local = repo.refs?.branches.find((x) => x.name === name);
  const tracks = (isCurrent ? repo.state?.upstream?.name : null) ?? local?.upstream ?? null;
  const up = onRemote(tracks);
  const ahead = isCurrent ? (repo.state?.upstream?.ahead ?? 0) : (local?.ahead ?? 0);
  pushCheck.reset();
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
      { kind: 'note', id: 'submodules', tone: 'warn', text: (v) => pushCheck.note([{ branch: name, remote: s(v, 'remote') }]) },
      { kind: 'check', id: 'upstream', label: 'Track the remote branch', value: !tracks, help: tracks ? `${name} tracks ${tracks} now.` : undefined },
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

/** Asks a remote, or a URL, whether it answers. It changes nothing. */
async function answers(body: { name: string } | { url: string }): Promise<Tried> {
  const r = await repo.run('Test the connection', async (id) => (await repo.api?.post('remote/test', body, id)) ?? null);
  if (r) return { ok: true, text: r.output ?? '' };
  const why = repo.problem;
  repo.problem = null;
  return { ok: false, text: why?.message ?? 'Stopped.' };
}

export async function testRemote(name: string): Promise<void> {
  const how = await answers({ name });
  if (how.ok) repo.say(how.text.replace(/^It /, `${name} `));
  else if (how.text !== 'Stopped.') repo.problem = { message: `${name} doesn’t answer. ${how.text}`, output: null };
}

export function addRemote(): void {
  repo.ask({
    title: 'Add a remote',
    fields: [
      nameField('name', 'Name', remotes().includes('origin') ? '' : 'origin'),
      { kind: 'text', id: 'url', label: 'URL', value: '', mono: true, validate: (v) => (v.trim() ? null : 'Give the remote’s URL.') },
      {
        kind: 'test',
        id: 'test',
        label: 'Test the connection',
        run: async (v) => (s(v, 'url').trim() ? answers({ url: s(v, 'url').trim() }) : { ok: false, text: 'Give the remote’s URL first.' }),
      },
    ],
    submit: (v) => (s(v, 'name') ? `Add ${s(v, 'name')}` : 'Add remote'),
    run: async (v) => {
      const r = await repo.write('Add remote', 'remote/add', { name: s(v, 'name').trim(), url: s(v, 'url').trim() }, `Added ${s(v, 'name')}.`);
      return !!r || !repo.problem;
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
      {
        kind: 'test',
        id: 'test',
        label: 'Test the connection',
        run: async (v) => {
          const [url, push] = [s(v, 'url').trim(), s(v, 'push_url').trim()];
          // Unchanged: the remote itself, with whatever git's config adds to it.
          if (url === r.fetch_url && push === r.push_url) return answers({ name });
          const how = await answers({ url });
          // Until someone sets it apart, the push URL follows the fetch URL.
          if (!how.ok || push === url || (push === r.push_url && r.push_url === r.fetch_url)) return how;
          const there = await answers({ url: push });
          return there.ok ? { ok: true, text: `${how.text} Its push URL answers too.` } : { ok: false, text: `Fetching works, but the push URL doesn’t: ${there.text}` };
        },
      },
    ],
    submit: () => 'Save remote',
    run: async (v) => {
      const body: Record<string, string> = { name };
      if (s(v, 'new_name') && s(v, 'new_name') !== name) body.new_name = s(v, 'new_name');
      if (s(v, 'url') !== r.fetch_url) body.url = s(v, 'url');
      if (s(v, 'push_url') !== r.push_url) body.push_url = s(v, 'push_url');
      const saved = await repo.write('Edit remote', 'remote/edit', body, `Saved ${s(v, 'new_name') || name}.`);
      return !!saved || !repo.problem;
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

/** The forge a CLI clones from: the one this repo is on when it's of that
 * kind, for people with one of their own. */
export function forgeHost(cli: ForgeCli): { host: string | null; name: string } {
  const f = repo.forge;
  const usual = cli === 'gh' ? { host: 'github.com', name: 'GitHub' } : { host: 'gitlab.com', name: 'GitLab' };
  if (!f?.host || f.cli !== cli || f.host === usual.host) return { host: null, name: usual.name };
  return { host: f.host, name: f.host };
}

/** Whether a clone into this folder joins the workspace, in words. */
function whereItGoes(into: string, root: string | undefined): string {
  const at = into.trim().replace(/\/+$/, '');
  if (!root || !at.startsWith('/')) return '';
  if (at === root || at.startsWith(`${root}/`)) return 'It joins this workspace: braid.toml lists it, and it gets a tab here and a place on the map.';
  return 'That’s outside this workspace’s folder, so the clone won’t have a tab here or a place on the map.';
}

/** Clones by URL, or one of the person's repos on GitHub or GitLab. */
export function clone(from?: ForgeCli): void {
  const ws = app.workspace;
  const forge = from && forgeHost(from);
  const what: Field =
    from && forge
      ? {
          kind: 'choose',
          id: 'url',
          label: `Your repos on ${forge.name}`,
          loading: `Asking ${forge.name} for your repos through ${from}…`,
          none: `You have no repos on ${forge.name}.`,
          missing: 'Pick a repo to clone.',
          load: async () => {
            const { repos, more } = await forgeRepos(from, forge.host);
            const marks = (r: ForgeRepo): string[] => [r.private && 'private', r.fork && 'fork', r.archived && 'archived'].filter((m) => typeof m === 'string');
            return {
              options: repos.map((r) => ({ value: r.name, label: r.name, about: r.about, marks: marks(r) })),
              note: more ? `The ${repos.length} with the latest changes. Clone any other by its URL.` : `${plural(repos.length, 'repo')}, the latest changes first.`,
            };
          },
        }
      : { kind: 'text', id: 'url', label: 'URL', value: '', mono: true, placeholder: 'https://… or git@…', validate: (v) => (v.trim() ? null : 'Give the URL to clone.') };
  repo.ask({
    title: forge ? `Clone from ${forge.name}` : 'Clone a repo',
    fields: [
      what,
      { kind: 'text', id: 'into', label: 'Into folder', value: ws?.root ?? '', mono: true, validate: (v) => (v.trim() ? null : 'Pick a folder.') },
      { kind: 'text', id: 'name', label: 'Folder name', value: '', mono: true, placeholder: 'The repo’s own name' },
      { kind: 'note', id: 'where', text: (v) => whereItGoes(s(v, 'into'), ws?.root) },
    ],
    submit: (v) => (from && s(v, 'url') ? `Clone ${s(v, 'url')}` : 'Clone'),
    run: async (v) => {
      const body = {
        url: s(v, 'url').trim(),
        into: s(v, 'into').trim(),
        name: s(v, 'name').trim() || undefined,
        ws: ws?.id,
        ...(from ? { via: from, host: forge?.host ?? undefined } : {}),
      };
      const r = await repo.run('Clone', (id) => cloneRepo(body, id));
      // Failed: what was typed is still there to put right.
      if (!r) return !repo.problem;
      if (r.added) app.workspaces = await api<WorkspaceInfo[]>('/v1/workspaces');
      repo.say(r.added ? `Cloned. ${basename(r.path)} is in the repo tabs now.` : `Cloned to ${r.path}. It isn’t in this workspace, so it has no tab here.`);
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
      revField('at', 'Start at', at ? repo.nameOf(start) : (pickedCommit() ? short(start) : current())),
      { kind: 'check', id: 'checkout', label: 'Check it out', value: true },
    ],
    submit: (v) => (b(v, 'checkout') ? 'Create and check out' : 'Create branch'),
    run: async (v) => {
      const name = s(v, 'name').trim();
      return switchTo('branch/create', { name, at: s(v, 'at').trim(), checkout: b(v, 'checkout') }, name, undefined, `Created ${name}.`);
    },
  });
}

/** The remote branch each of these tracks, when it's there and no branch
 * that stays tracks it too: what can go, or be renamed, with them. */
function copiesOf(names: string[]): string[] {
  const all = repo.refs?.branches ?? [];
  const there = new Set(repo.refs?.remotes.flatMap((r) => r.branches.map((b) => b.full)));
  const up = (br: RepoBranch): string[] => (br.upstream && !br.gone && there.has(br.upstream) ? [br.upstream] : []);
  const kept = new Set(all.filter((br) => !names.includes(br.name)).flatMap(up));
  return [...new Set(all.filter((br) => names.includes(br.name)).flatMap(up))].filter((u) => !kept.has(u));
}

/** The remotes of remote branches: `origin`, or `origin and fork`. */
const remotesOf = (full: string[]): string => [...new Set(full.map((f) => onRemote(f)?.remote ?? f))].join(' and ');

export function renameBranch(from: string): void {
  const [copy] = copiesOf([from]);
  const remote = copy ? remotesOf([copy]) : '';
  repo.ask({
    title: `Rename ${from}`,
    fields: [
      nameField('to', 'New name', from, (v) => (v.trim() === from ? 'That’s its name already.' : badRefName(v))),
      ...(copy
        ? [
            { kind: 'check', id: 'remote', label: `Rename ${copy} too`, value: false } as const,
            {
              kind: 'note',
              id: 'warn',
              text: (v: Values) =>
                b(v, 'remote')
                  ? `On ${remote}, ${copy} goes and ${remote}/${s(v, 'to').trim() || '…'} takes its place, for everyone who uses it. An open pull request from it closes. Commits you haven’t pushed stay here. Braid can undo the rename here, not on ${remote}.`
                  : '',
            } as const,
          ]
        : []),
    ],
    submit: (v) => `Rename to ${s(v, 'to') || '…'}${copy && b(v, 'remote') ? ` here and on ${remote}` : ''}`,
    run: async (v) => {
      const to = s(v, 'to').trim();
      if (to === from) return;
      const both = copy !== undefined && b(v, 'remote');
      await repo.write(
        'Rename branch',
        'branch/rename',
        { from, to, on_remote: both ? copy : null },
        `Renamed ${from} to ${to}${both ? ` here and on ${remote}` : ''}.`,
      );
    },
  });
}

export function deleteBranches(names: string[]): void {
  if (!names.length) return;
  if (names.includes(repo.state?.head.branch ?? '')) {
    repo.say('You can’t delete the branch you’re on. Check out another one first.');
    return;
  }
  const what = branchCount(names);
  const copies = copiesOf(names);
  const remote = remotesOf(copies);
  const both = (v: Values): boolean => copies.length > 0 && b(v, 'remote');
  repo.ask({
    title: `Delete ${what}`,
    fields: [
      {
        kind: 'note',
        id: 'why',
        text: (v) =>
          both(v)
            ? `Delete ${what} from this repo, and ${copies.join(', ')}? Everyone who uses ${remote} loses ${copies.length === 1 ? 'it' : 'them'} there. Braid can undo the deletion here, not on ${remote}.`
            : `Delete ${what} from this repo? Remote branches stay. Braid can undo this.`,
      },
      ...(copies.length
        ? [
            {
              kind: 'check',
              id: 'remote',
              label: `Delete ${copies.length === 1 ? copies[0] : `the ${copies.length} remote branches they track`} too`,
              value: false,
            } as const,
          ]
        : []),
    ],
    submit: (v) => `Delete ${what}${both(v) ? ` here and on ${remote}` : ''}`,
    danger: true,
    run: async (v) => {
      await deleteNamed(names, both(v) ? copies : []);
    },
  });
}

/** One branch by name, more as a count. */
const branchCount = (names: string[]): string => (names.length === 1 ? (names[0] ?? '') : plural(names.length, 'branch', 'branches'));

/** Deletes branches, with the remote branches `copies` that they track.
 * braidd deletes none when some have commits no other branch has: then this
 * asks which of those to delete anyway. */
export async function deleteNamed(names: string[], copies: string[] = []): Promise<void> {
  const del = (list: string[], force: boolean): Promise<unknown> => {
    const going = copies.filter((c) => list.some((n) => repo.refs?.branches.find((x) => x.name === n)?.upstream === c));
    return repo.write(
      'Delete branches',
      'branch/delete',
      { names: list, force, on_remotes: going },
      `Deleted ${branchCount(list)}${going.length ? ` here and on ${remotesOf(going)}` : ''}.`,
    );
  };
  await del(names, false);
  const lost = repo.problem?.unmerged;
  if (!lost?.length) return;
  repo.problem = null;
  const undoable = copies.length ? `Braid can undo the deletion here, not on ${remotesOf(copies)}.` : 'Braid can undo this.';
  const has = (u: { name: string; commits: number }): string => `${u.name} has ${plural(u.commits, 'commit')} that no other branch has`;
  if (names.length === 1 && lost[0]) {
    repo.confirm('Delete unmerged work', `${has(lost[0])}. Delete it anyway? ${undoable}`, `Delete ${names[0]}`, () => del(names, true));
    return;
  }
  const chosen = (v: Values): string[] => names.filter((n) => !lost.some((u) => u.name === n) || b(v, `b:${n}`));
  repo.ask({
    title: 'Delete unmerged work',
    fields: [
      { kind: 'note', id: 'why', text: 'Nothing is deleted yet. Some of these have commits that no other branch has: tick the ones to delete anyway. ' + undoable },
      ...lost.map((u): Field => ({ kind: 'check', id: `b:${u.name}`, label: `${u.name} (${plural(u.commits, 'commit')} only here)`, value: false })),
    ],
    submit: (v) => (chosen(v).length ? `Delete ${branchCount(chosen(v))}` : 'Delete nothing'),
    danger: true,
    run: async (v) => {
      if (chosen(v).length) await del(chosen(v), true);
    },
  });
}

/** Deletes branches on their remotes, one push per remote. braidd refuses a
 * push when one of its branches changed since the last fetch. */
export function deleteRemoteBranches(list: RepoRemoteBranch[]): void {
  if (!list.length) return;
  const on = [...new Set(list.map((x) => x.remote))];
  const what = list.length === 1 ? (list[0]?.full ?? '') : `${list.length} remote branches`;
  const them = list.length === 1 ? 'the branch' : 'them';
  repo.confirm(
    `Delete ${what}`,
    `Delete ${list.map((x) => x.full).join(', ')}? Everyone who uses ${on.join(' and ')} loses ${them} there, and Braid can’t undo it. Your local branches stay.`,
    `Delete ${what}`,
    async () => {
      for (const remote of on) {
        const names = list.filter((x) => x.remote === remote).map((x) => x.name);
        const done = names.length === 1 ? `Deleted ${remote}/${names[0]}.` : `Deleted ${names.length} branches on ${remote}.`;
        if (!(await repo.write('Delete remote branches', 'remote/delete-branch', { remote, names }, done))) return;
      }
    },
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

/** What fast-forwarding would move: branches that are only behind, and not
 * checked out in another worktree. */
export const canFastForward = (br: RepoBranch): boolean => !!br.upstream && !br.gone && br.behind > 0 && br.ahead === 0 && !br.worktree;

export function fastForwardAll(list: RepoBranch[]): void {
  void repo.write(
    'Fast-forward',
    'branch/ff',
    { branches: list.map((x) => x.name) },
    `Fast-forwarded ${list.length === 1 ? list[0]?.name : plural(list.length, 'branch', 'branches')}.`,
  );
}

/** Pushes several branches, each to the one it tracks; those that track
 * none go to one remote, under their own names, and track that. */
export function pushBranches(list: RepoBranch[]): void {
  if (!remotes().length) {
    repo.say('This repo has no remotes. Add one to push.');
    return;
  }
  const what = plural(list.length, 'branch', 'branches');
  const fresh = list.filter((x) => !onRemote(x.upstream));
  const places = (v: Values): { branch: string; remote: string; to: string; track: boolean }[] =>
    list.map((x) => {
      const up = onRemote(x.upstream);
      return { branch: x.name, remote: up?.remote ?? s(v, 'remote'), to: up?.branch ?? x.name, track: !up };
    });
  pushCheck.reset();
  repo.ask({
    title: `Push ${what}`,
    fields: [
      ...(fresh.length
        ? [
            {
              kind: 'select',
              id: 'remote',
              label: `${fresh.map((x) => x.name).join(', ')} to`,
              value: defaultRemote(),
              options: remotes().map((r) => ({ value: r, label: r })),
              help: 'Not on a remote yet. From then on it’s tracked there.',
            } as Field,
          ]
        : []),
      {
        kind: 'code',
        id: 'places',
        label: 'What goes where',
        text: (v) =>
          places(v)
            .map((x, i) => {
              const n = list[i]?.ahead ?? 0;
              return `${x.branch} → ${x.remote}/${x.to}${x.track ? ' (new)' : n ? ` (${plural(n, 'commit')})` : ' (nothing new)'}`;
            })
            .join('\n'),
      },
      { kind: 'note', id: 'submodules', tone: 'warn', text: (v) => pushCheck.note(places(v)) },
    ],
    submit: () => `Push ${what}`,
    run: async (v) => {
      await repo.write('Push', 'push/branches', { branches: places(v) }, `Pushed ${what}.`);
    },
  });
}

/** Gives a submodule a tab of its own, as a repo of this workspace. */
export async function openSubmodule(path: string): Promise<void> {
  const at = repo.api;
  if (!at) return;
  const name = basename(path);
  const all = app.workspace?.repos ?? [];
  const here = all.find((r) => r.id === app.repo)?.path;
  const known = all.some((r) => !r.error && r.path === (here && here !== '.' ? `${here}/${path}` : path));
  const open = async (): Promise<boolean> => {
    try {
      const r = await at.post<{ repo: string; name: string; added: boolean }>('submodule/open', { path });
      if (r.added) app.workspaces = await api<WorkspaceInfo[]>('/v1/workspaces');
      app.openRepo(r.repo, null);
      if (r.added) repo.say(`${r.name} has a tab of its own now.`);
      return true;
    } catch (e) {
      repo.problem = failure(e);
      return false;
    }
  };
  if (known) {
    await open();
    return;
  }
  repo.ask({
    title: `Open ${name} as its own repo`,
    fields: [
      {
        kind: 'note',
        id: 'what',
        text: `${path} joins this workspace: it gets a tab here and a place on the map, and braid.toml lists it. Its files stay where they are.`,
      },
    ],
    submit: () => `Open ${name}`,
    run: open,
  });
}

/** Checks out a branch by name; a remote branch gets a local branch that
 * tracks it, unless one of that name exists. */
export function checkoutBranch(name: string): void {
  if (name === repo.state?.head.branch) {
    repo.say(`You’re on ${name} already.`);
    return;
  }
  void switchTo('checkout', { rev: name }, name);
}

/** Checks something out. When local changes are in the way, asks whether to
 * take them along: `then` runs once it's checked out, now or after that.
 * False when it wasn't and nothing was asked. */
export async function switchTo(path: 'checkout' | 'branch/create', body: object, name: string, then?: () => void, on = `On ${name} now.`): Promise<boolean> {
  const title = path === 'checkout' ? 'Check out' : 'New branch';
  const r = await repo.write(title, path, body, on);
  if (r) {
    then?.();
    return true;
  }
  const files = repo.problem?.in_the_way;
  if (!files?.length) return false;
  repo.problem = null;
  repo.ask({
    title: `Take your changes to ${name}?`,
    fields: [
      {
        kind: 'note',
        id: 'why',
        text: `Nothing is checked out yet: ${name} has other versions of ${files.length > 3 ? plural(files.length, 'file') : files.join(', ')} you changed. Braid can stash your changes, check out ${name} and put them back. Where they don’t fit, you get conflicts to resolve, and the stash keeps them whole. You can undo it all in one step.`,
      },
    ],
    submit: () => 'Stash, check out and reapply',
    run: async () => {
      const again = await repo.write(title, path, { ...body, stash: true }, `${on} Your changes came along.`);
      if (!again) return !repo.problem;
      if (again.ok) then?.();
      else {
        const n = again.conflicts?.length ?? 0;
        const where = n ? `conflict in ${plural(n, 'file')}` : 'couldn’t all be put back';
        repo.say(`${on} Your changes ${where}. They’re whole in the newest stash too: drop it once you’re done.`);
      }
      return true;
    },
  });
  return true;
}

export function checkoutRemote(rb: RepoRemoteBranch): void {
  const local = repo.refs?.branches.find((x) => x.name === rb.name);
  if (local) {
    checkoutBranch(local.name);
    return;
  }
  void switchTo('checkout', { rev: rb.full, create: rb.name, track: true }, rb.name, undefined, `On ${rb.name} now, tracking ${rb.full}.`);
}

/** Checks out a branch, here or on a remote, in a worktree of its own
 * beside the repo, leaving this checkout as it is. */
export function checkoutWorktree(from: RepoBranch | RepoRemoteBranch): void {
  const rb = 'full' in from ? from : null;
  const full = rb?.full ?? from.name;
  const local = repo.refs?.branches.find((x) => x.name === from.name);
  const at = local?.current ? 'here' : local?.worktree ? `in ${local.worktree}` : null;
  if (at) {
    repo.say(`${from.name} is checked out ${at} already.`);
    return;
  }
  const main = repo.refs?.worktrees.find((w) => w.main)?.path ?? repo.state?.root ?? repo.repoName;
  const folder = (v: Values): string => `${basename(main)}.worktrees/${slug(s(v, 'name')) ?? '…'}`;
  repo.ask({
    title: `Check out ${full} as a worktree`,
    fields: [
      {
        kind: 'text',
        id: 'name',
        label: 'Folder name',
        value: slug(from.name) ?? '',
        mono: true,
        validate: (v) => (slug(v) ? null : 'Use letters or digits.'),
      },
      {
        kind: 'note',
        id: 'where',
        text: (v) =>
          `${local || !rb ? from.name : `A new branch ${from.name}, tracking ${full},`} is checked out in ${folder(v)}. This checkout stays as it is. The repo’s setup command runs there, if it has one.`,
      },
      { kind: 'check', id: 'show', label: 'Show it here afterwards', value: true },
    ],
    submit: () => 'Check out as a worktree',
    run: async (v) => {
      const id = app.repo;
      if (!id) return;
      const wt = await repo.run('Check out as a worktree', () => app.createWorktree(id, s(v, 'name'), '', full));
      if (!wt) return false;
      repo.say(`${wt.branch ?? from.name} is checked out in ${folder(v)}.`);
      if (b(v, 'show')) app.openRepo(id, wt.path);
    },
  });
}

export function checkoutCommit(sha: string): void {
  repo.confirm(
    `Check out ${short(sha)}`,
    `Check out ${short(sha)} without a branch? New commits won’t be on any branch until you create one.`,
    'Check out commit',
    () => switchTo('checkout', { rev: sha }, short(sha), undefined, `HEAD is at ${short(sha)}, on no branch.`),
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
      revField('at', 'On commit', at || pickedCommit() ? short(start) : current()),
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
      if (r && b(v, 'push')) await repo.write('Push tag', 'tag/push', { remote: defaultRemote(), names: [name] }, `Pushed ${name} to ${defaultRemote()}.`);
    },
  });
}

export function pushTags(names: string[]): void {
  const rs = remotes();
  if (!rs.length) {
    repo.say('This repo has no remotes. Add one to push.');
    return;
  }
  const what = names.length === 1 ? names[0] : plural(names.length, 'tag');
  repo.ask({
    title: `Push ${what}`,
    fields: [
      { kind: 'note', id: 'why', text: `Push ${names.join(', ')}? A tag the remote has already, on another commit, is refused.` },
      { kind: 'select', id: 'remote', label: 'To', value: defaultRemote(), options: rs.map((r) => ({ value: r, label: r })) },
    ],
    submit: (v) => `Push ${what} to ${s(v, 'remote')}`,
    run: async (v) => {
      const remote = s(v, 'remote');
      await repo.write('Push tags', 'tag/push', { remote, names }, `Pushed ${what} to ${remote}.`);
    },
  });
}

export function deleteTags(names: string[]): void {
  if (!names.length) return;
  const what = names.length === 1 ? names[0] : plural(names.length, 'tag');
  const rs = remotes();
  repo.ask({
    title: `Delete ${what}`,
    fields: [
      {
        kind: 'note',
        id: 'why',
        text: (v) =>
          b(v, 'remote')
            ? `Delete ${names.join(', ')} here and on ${defaultRemote()}? Braid can undo the deletion here, not on ${defaultRemote()}.`
            : `Delete ${names.join(', ')} from this repo? Braid can undo this.`,
      },
      ...(rs.length ? [{ kind: 'check', id: 'remote', label: `Also delete on ${defaultRemote()}`, value: false } as Field] : []),
    ],
    submit: (v) => `Delete ${what}${b(v, 'remote') ? ` here and on ${defaultRemote()}` : ''}`,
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
      revField('rev', 'Merge', rev ?? pickedName()),
      {
        kind: 'select',
        id: 'how',
        label: 'How',
        value: 'auto',
        options: [
          { value: 'auto', label: 'Fast-forward when possible, else make a merge commit' },
          { value: 'no', label: 'Always make a merge commit' },
          { value: 'only', label: 'Only fast-forward: refuse if a merge commit is needed' },
          { value: 'stop', label: 'Merge, but stop before committing' },
          { value: 'squash', label: 'Squash: stage its changes, without a merge' },
        ],
      },
      { kind: 'textarea', id: 'message', label: 'Message', value: '', rows: 2, help: 'Leave empty for git’s own message.' },
      { kind: 'note', id: 'predict', text: (v) => foresee('merge', s(v, 'rev').trim(), into), tone: () => predictor.tone },
    ],
    submit: (v) => `Merge ${s(v, 'rev') || '…'} into ${into}`,
    run: async (v) => {
      const rev = s(v, 'rev').trim();
      const how = s(v, 'how');
      const done: Record<string, string> = {
        stop: `Merged ${rev} into ${into}. Look it over, then commit it.`,
        squash: `The changes of ${rev} are staged on ${into}. Commit them to keep them.`,
      };
      const r = await repo.write(
        'Merge',
        'merge',
        {
          rev,
          ff: how === 'no' || how === 'stop' ? 'no' : how === 'only' ? 'only' : 'auto',
          squash: how === 'squash',
          no_commit: how === 'stop',
          message: s(v, 'message').trim() || null,
        },
        done[how] ?? `Merged ${rev} into ${into}.`,
      );
      if (r?.ok && done[how]) repo.mode = 'changes';
    },
  });
}

/** The note's words for one revision, or nothing until there is one. */
const foresee = (op: 'merge' | 'rebase', rev: string, into: string): string => predictor.note(rev ? { op, rev } : null, rev, into);

export function rebaseOnto(onto?: string): void {
  const branch = current();
  predictor.reset();
  repo.ask({
    title: `Rebase ${branch}`,
    fields: [
      revField('onto', 'Onto', onto ?? (pickedName() || (upstream() ? `${upstream()?.remote}/${upstream()?.branch}` : ''))),
      { kind: 'check', id: 'interactive', label: 'Choose what happens to each commit first', value: false },
      { kind: 'check', id: 'autostash', label: 'Stash local changes first and reapply them', value: true },
      { kind: 'check', id: 'update_refs', label: 'Move branches that point into the rebased commits too', value: false },
      { kind: 'note', id: 'predict', text: (v) => foresee('rebase', s(v, 'onto').trim(), branch), tone: () => predictor.tone },
    ],
    submit: (v) => (b(v, 'interactive') ? 'Plan the rebase' : `Rebase ${branch} onto ${s(v, 'onto') || '…'}`),
    run: async (v) => {
      const target = s(v, 'onto').trim();
      if (b(v, 'interactive')) {
        repo.rebase = { onto: target, label: target, moveBranches: b(v, 'update_refs') };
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

/** Interactive rebase of the commits after `onto`, or of every one. */
export function interactive(onto: string | null, label?: string): void {
  if (repo.state?.op) {
    repo.say('Finish or abort the operation in progress first.');
    return;
  }
  repo.rebase = { onto, label: label ?? (onto ? short(onto) : 'the first commit') };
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

/** Whether replaying these commits conflicts, with the side of the merges
 * among them that's chosen. */
function predictField(op: 'cherry-pick' | 'revert', shas: string[], what: string): Field {
  predictor.reset();
  return {
    kind: 'note',
    id: 'predict',
    text: (v) => predictor.note({ op, revs: shas, mainline: s(v, 'mainline') ? Number(s(v, 'mainline')) : null }, what, current()),
    tone: () => predictor.tone,
  };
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
      predictField('cherry-pick', shas, what),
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
      predictField('revert', shas, what),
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
            ? `A hard reset discards changes in ${plural(changed, 'file')} as well as the commits after ${short(to)}. Braid keeps a copy of both, so you can undo it.`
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

export function stashDrop(list: Stash[]): void {
  if (!list.length) return;
  const what = list.length === 1 ? `stash@{${list[0]?.index}}` : plural(list.length, 'stash', 'stashes');
  repo.confirm(`Drop ${what}`, `Drop ${list.map((x) => x.message || `stash@{${x.index}}`).join(', ')}? Braid can undo this.`, `Drop ${what}`, () =>
    repo.write('Drop stash', 'stash/drop', { indexes: list.map((x) => x.index), shas: list.map((x) => x.sha) }, `Dropped ${what}.`),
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
      revField('from', 'From', pickedName()),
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
  const st = repo.state;
  const name = st?.op?.kind;
  if (!st || !name) return;
  if (action === 'abort') {
    repo.confirm(
      `Abort the ${name}`,
      abortText(st),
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
    { id: 'g:fetch-all', label: 'Fetch all repos', detail: 'Every repo of this workspace', run: () => void fetchAll() },
    { id: 'g:auto-fetch', label: 'Fetch in the background', detail: 'How often, or never', run: () => void autoFetch() },
    { id: 'g:pull', label: pullLabel(up?.behind ?? 0, up?.name ?? null), hint: 'L', run: () => pull() },
    { id: 'g:push', label: pushLabel(up?.ahead ?? 0, up?.name ?? null), hint: 'P', run: () => push() },
    { id: 'g:commit', label: 'Write the commit message', hint: 'C', run: () => focusMessage() },
    { id: 'g:branch', label: 'New branch', hint: 'B', run: () => newBranch() },
    { id: 'g:tag', label: 'New tag', hint: 'T', run: () => newTag() },
    { id: 'g:merge', label: `Merge into ${current()}`, hint: 'M', run: () => merge() },
    { id: 'g:rebase', label: `Rebase ${current()} onto…`, hint: 'R', run: () => rebaseOnto() },
    { id: 'g:edit-all', label: `Edit the commits of ${current()} from the first one`, run: () => interactive(null) },
    { id: 'g:stage-all', label: 'Stage every change', run: () => void repo.write('Stage all', 'stage', { paths: [], all: true }) },
    { id: 'g:unstage-all', label: 'Unstage every change', run: () => void repo.write('Unstage all', 'unstage', { paths: [], all: true }) },
    { id: 'g:discard-all', label: 'Discard every unstaged change', run: () => discardAll() },
    { id: 'g:stash', label: 'Stash changes', run: () => stashPush() },
    { id: 'g:compare', label: 'Compare two branches, tags or commits', run: () => compareTwo() },
    { id: 'g:undo', label: 'Undo the last git action', hint: '⌘Z', run: () => void repo.undo() },
    { id: 'g:undos', label: 'Show what can be undone', run: () => (repo.panel = { kind: 'undo' }) },
    { id: 'g:activity', label: 'Show git activity', run: () => (repo.activityOpen = true) },
    { id: 'g:reflog', label: 'Show the reflog', run: () => (repo.mode = 'reflog') },
    { id: 'g:remote', label: 'Add a remote', run: () => addRemote() },
    { id: 'g:clone', label: 'Clone a repo by its URL', run: () => clone() },
    { id: 'g:clone-gh', label: `Clone a repo from ${forgeHost('gh').name}`, run: () => clone('gh') },
    { id: 'g:clone-glab', label: `Clone a repo from ${forgeHost('glab').name}`, run: () => clone('glab') },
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
