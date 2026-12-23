// The git client's G6 and G7 actions (docs/plan/06-git-client.md): open in
// the editor, a terminal or the file manager; external diff and merge
// tools; line history; Git LFS; Git Flow; custom commands; cleaning up
// branches; renaming stashes; new repos; pull requests through gh or glab;
// and AI steps through the person's own agent CLI. The palette, menus and
// toolbar call these; actions.ts keeps the everyday ones.

import { api } from '../api.ts';
import { app } from '../app.svelte.ts';
import { cancelActivity, failure, initRepo } from './api.ts';
import * as act from './actions.ts';
import { staleChoices } from './cleanup.ts';
import type { Field, Values } from './dialogs.ts';
import { dropChoices, type DropAction, type Dragged, type DropTarget } from './drop.ts';
import { filterTemplates, findTemplate, newLines } from './ignore.ts';
import type { LineSpot } from './lines.ts';
import { repo } from './store.svelte.ts';
import { badRefName, plural, refName, short } from './text.ts';
import type { WorkspaceInfo } from '../types.ts';
import type { AgentId, CommandOn, CustomCommand, Editors, EditorUse, FlowKind } from './types.ts';

const s = (v: Values, id: string): string => (typeof v[id] === 'string' ? (v[id] as string) : '');
const b = (v: Values, id: string): boolean => v[id] === true;

// Open in ----------------------------------------------------------------

/** Opens the repo, a folder or a file (at a line) in the editor, a terminal
 * or the file manager, through braidd on this machine. */
export async function openIn(what: 'files' | 'terminal' | 'editor', path: string | null = null, line: number | null = null): Promise<void> {
  const a = repo.api;
  if (!a) return;
  try {
    const r = await a.open(what, path, line);
    if (!r.ok) repo.problem = { message: r.message || 'Braid couldn’t open that.', output: null };
    else if (r.message) repo.say(r.message);
  } catch (e) {
    repo.problem = failure(e);
  }
}

/** The editor's name in words, with what picked it. */
export function editorWords(u: EditorUse | null): string {
  if (!u) return 'the system’s text editor';
  const from = { setting: '', 'core.editor': ', from git’s core.editor', VISUAL: ', from $VISUAL', installed: ', found on this machine' };
  return `${u.name}${from[u.why]}`;
}

/** Which editor files open in, on this machine. */
export async function chooseEditor(): Promise<void> {
  const a = repo.api;
  if (!a) return;
  let e: Editors;
  try {
    e = await a.editors();
  } catch (x) {
    repo.problem = failure(x);
    return;
  }
  const own = !!e.setting && !e.editors.some((x) => x.id === e.setting);
  const OWN = 'own';
  repo.ask({
    title: 'Choose the editor',
    fields: [
      ...(e.problem ? [{ kind: 'note' as const, id: 'problem', text: `${e.problem} Fix the file before changing it here.`, tone: 'crit' as const }] : []),
      {
        kind: 'select',
        id: 'editor',
        label: 'Open files in',
        value: own ? OWN : (e.setting ?? ''),
        options: [
          { value: '', label: `Automatic (${editorWords(e.automatic)})` },
          ...(own ? [{ value: OWN, label: `Your own command: ${e.setting}` }] : []),
          ...e.editors.filter((x) => x.installed || x.id === e.setting).map((x) => ({ value: x.id, label: x.installed ? x.name : `${x.name} (not found here)` })),
        ],
      },
      { kind: 'note', id: 'where', text: `For every repo on this machine. To run another editor, write its command in ${e.file}: editor = "my-editor --line {line} {file}"` },
    ],
    submit: () => 'Save',
    run: async (v) => {
      if (v.editor === OWN) return;
      try {
        const now = await a.setEditor(String(v.editor ?? '') || null);
        repo.say(`Files open in ${editorWords(now.uses).replace(/, .*/, '')}.`);
      } catch (x) {
        repo.problem = failure(x);
      }
    },
  });
}

/** The file manager's name here. */
export const filesName = (): string => (/Mac/i.test(navigator.platform) ? 'Finder' : 'the file manager');

/** git difftool or mergetool with the tool git config names. braidd
 * answers once it's open, not when it's closed. */
export function externalTool(kind: 'diff' | 'merge', path: string, from: 'work' | 'index' | 'commit' | null = null, sha: string | null = null): void {
  const title = kind === 'diff' ? `Open ${path} in the diff tool` : `Open ${path} in the merge tool`;
  void repo.write(title, 'external', { kind, path, from, sha }, `Opened ${path} in your ${kind} tool. You can keep working here meanwhile.`);
}

// Line history -----------------------------------------------------------

/** The commits that changed some lines of a file, counted in the version
 * they were picked in. */
export function showLineHistory(at: LineSpot): void {
  repo.path = at.path;
  repo.lines = at;
  repo.mode = 'file';
}

// Git LFS ------------------------------------------------------------------

export function lfsTrack(pattern = ''): void {
  repo.ask({
    title: 'Track files with Git LFS',
    fields: [
      {
        kind: 'text',
        id: 'pattern',
        label: 'Files matching',
        value: pattern,
        mono: true,
        placeholder: '*.psd',
        help: 'A pattern for .gitattributes, like *.psd or assets/**/*.mp4.',
        validate: (v) => (v.trim() ? null : 'Give a pattern.'),
      },
    ],
    submit: (v) => `Track ${s(v, 'pattern').trim() || 'files'} with LFS`,
    run: async (v) => {
      const p = s(v, 'pattern').trim();
      await repo.write('Track with LFS', 'lfs', { action: 'track', pattern: p }, `Git LFS tracks ${p} now. Commit .gitattributes to share it.`);
    },
  });
}

export function lfsUntrack(pattern: string): void {
  repo.confirm(
    `Stop tracking ${pattern}`,
    `Stop tracking ${pattern} with Git LFS? Files already stored in LFS stay there; new changes to matching files are stored in git itself.`,
    `Stop tracking ${pattern}`,
    () => repo.write('Untrack from LFS', 'lfs', { action: 'untrack', pattern }, `Git LFS no longer tracks ${pattern}.`),
    false,
  );
}

export function lfsPull(): void {
  void repo.write('Download LFS files', 'lfs', { action: 'pull' }, 'Downloaded the LFS files this checkout needs.');
}

export function lfsPrune(): void {
  repo.confirm(
    'Prune LFS files',
    'Delete local copies of LFS files that no recent commit needs? They stay on the LFS server and download again when needed.',
    'Prune LFS files',
    () => repo.write('Prune LFS files', 'lfs', { action: 'prune' }, 'Pruned old LFS files.'),
    false,
  );
}

export function lfsInstall(): void {
  void repo.write('Set up Git LFS', 'lfs', { action: 'install' }, 'Git LFS is set up in this repo.');
}

export function lfsLock(path: string): void {
  void repo.write(`Lock ${path}`, 'lfs', { action: 'lock', path }, `Locked ${path}.`);
}

export function lfsUnlock(path: string, owner: string | null = null): void {
  const mine = owner === null;
  repo.confirm(
    `Unlock ${path}`,
    mine
      ? `Unlock ${path} so others can change it?`
      : `${path} is locked by ${owner}. Force the unlock? Their changes may conflict with yours.`,
    mine ? `Unlock ${path}` : 'Force unlock',
    () => repo.write(`Unlock ${path}`, 'lfs', { action: 'unlock', path, force: !mine }, `Unlocked ${path}.`),
    !mine,
  );
}

export function lfsShowLocks(): void {
  repo.panel = { kind: 'locks' };
}

// Git Flow -------------------------------------------------------------------

export function flowInit(): void {
  const names = new Set(repo.refs?.branches.map((x) => x.name) ?? []);
  const main = names.has('main') ? 'main' : names.has('master') ? 'master' : repo.defaultBranch;
  const pref = (id: string, label: string, value: string): Field => ({
    kind: 'text',
    id,
    label,
    value,
    mono: true,
    validate: (v) => (v.trim() && !v.endsWith('/') ? 'End the prefix with /.' : null),
  });
  repo.ask({
    title: 'Set up Git Flow',
    fields: [
      { kind: 'text', id: 'main', label: 'Releases go to', value: main, mono: true, validate: (v) => badRefName(v) },
      { kind: 'text', id: 'develop', label: 'Work comes together on', value: 'develop', mono: true, validate: (v) => badRefName(v) },
      pref('feature', 'Feature branches start with', 'feature/'),
      pref('release', 'Release branches start with', 'release/'),
      pref('hotfix', 'Hotfix branches start with', 'hotfix/'),
      { kind: 'text', id: 'version_tag', label: 'Version tags start with', value: '', mono: true, placeholder: 'v (optional)' },
      {
        kind: 'note',
        id: 'how',
        text: (v) =>
          names.has(s(v, 'develop')) ? '' : `Braid creates ${s(v, 'develop') || 'develop'} from ${s(v, 'main') || main} if it doesn’t exist.`,
      },
    ],
    submit: () => 'Set up Git Flow',
    run: async (v) => {
      await repo.write(
        'Set up Git Flow',
        'flow/init',
        {
          main: s(v, 'main').trim(),
          develop: s(v, 'develop').trim(),
          feature: s(v, 'feature').trim(),
          release: s(v, 'release').trim(),
          hotfix: s(v, 'hotfix').trim(),
          version_tag: s(v, 'version_tag').trim(),
        },
        'Git Flow is set up.',
      );
    },
  });
}

const FLOW_WORDS: Record<FlowKind, { a: string; from: (m: string, d: string) => string }> = {
  feature: { a: 'feature', from: (_m, d) => d },
  release: { a: 'release', from: (_m, d) => d },
  hotfix: { a: 'hotfix', from: (m) => m },
};

export function flowStart(kind: FlowKind): void {
  const f = repo.flow;
  if (!f?.initialized) {
    flowInit();
    return;
  }
  const prefix = f.prefixes[kind];
  const from = FLOW_WORDS[kind].from(f.main, f.develop);
  repo.ask({
    title: `Start a ${FLOW_WORDS[kind].a}`,
    fields: [
      {
        kind: 'text',
        id: 'name',
        label: kind === 'feature' ? 'Feature name' : 'Version',
        value: '',
        mono: true,
        placeholder: kind === 'feature' ? 'cart-totals' : '1.4.0',
        transform: refName,
        validate: (v) => (v.trim() ? badRefName(`${prefix}${v}`) : 'Give it a name.'),
      },
      { kind: 'text', id: 'base', label: 'Start from', value: from, mono: true, help: `Usually ${from}.` },
    ],
    submit: (v) => `Start ${prefix}${s(v, 'name') || '…'}`,
    run: async (v) => {
      const name = s(v, 'name').trim();
      await repo.write(
        `Start ${kind}`,
        'flow/start',
        { kind, name, base: s(v, 'base').trim() || null },
        `On ${prefix}${name} now.`,
      );
    },
  });
}

export function flowFinish(kind: FlowKind, name: string): void {
  const f = repo.flow;
  if (!f) return;
  const branch = `${f.prefixes[kind]}${name}`;
  const into = kind === 'feature' ? f.develop : `${f.main} and ${f.develop}`;
  const tagged = kind !== 'feature';
  repo.ask({
    title: `Finish ${branch}`,
    fields: [
      {
        kind: 'note',
        id: 'what',
        text: tagged
          ? `Merges ${branch} into ${f.main}, tags it ${f.version_tag}${name}, then merges it into ${f.develop}.`
          : `Merges ${branch} into ${f.develop}.`,
      },
      ...(tagged ? ([{ kind: 'textarea', id: 'tag_message', label: 'Tag message', value: `Release ${name}`, rows: 2 }] as Field[]) : []),
      { kind: 'check', id: 'keep', label: `Keep ${branch} afterwards`, value: false },
      { kind: 'note', id: 'conflicts', text: 'If a merge stops on conflicts, resolve them, then finish again: done steps are skipped.' },
    ],
    submit: () => `Finish ${branch} into ${into}`,
    run: async (v) => {
      await repo.write(
        `Finish ${kind}`,
        'flow/finish',
        { kind, name, tag_message: tagged ? s(v, 'tag_message').trim() || null : null, keep_branch: b(v, 'keep') },
        `Finished ${branch}.`,
      );
    },
  });
}

// Custom commands ----------------------------------------------------------

/** Commands for something: the person's own, then the repo's once trusted. */
export function commandsFor(on: CommandOn): CustomCommand[] {
  const c = repo.commands;
  if (!c) return [];
  const repoOnes = c.repo_trusted ? c.repo : [];
  return [...c.user, ...repoOnes].filter((x) => x.on === on);
}

export interface CommandContext {
  sha?: string | null;
  branch?: string | null;
  file?: string | null;
}

/** Runs a custom command: asks for its inputs, confirms when it says to,
 * then braidd runs it as an activity (or hands back its URL). */
export function runCommand(cmd: CustomCommand, ctx: CommandContext = {}): void {
  if (cmd.source === 'repo' && !repo.commands?.repo_trusted) {
    trustCommands();
    return;
  }
  const fields: Field[] = cmd.inputs.map((i): Field => {
    if (i.kind === 'checkbox') return { kind: 'check', id: `in:${i.id}`, label: i.label, value: i.default === 'true' || i.default === '1' };
    if (i.kind === 'choice')
      return {
        kind: 'select',
        id: `in:${i.id}`,
        label: i.label,
        value: i.default || (i.options[0] ?? ''),
        options: i.options.map((o) => ({ value: o, label: o })),
      };
    return { kind: 'text', id: `in:${i.id}`, label: i.label, value: i.default };
  });
  const go = async (v: Values): Promise<void> => {
    const inputs: Record<string, string> = {};
    for (const i of cmd.inputs) {
      const x = v[`in:${i.id}`];
      inputs[i.id] = typeof x === 'boolean' ? (x ? 'true' : 'false') : (x ?? '');
    }
    const r = await repo.write(cmd.name, 'commands/run', {
      id: cmd.id,
      source: cmd.source,
      sha: ctx.sha ?? null,
      branch: ctx.branch ?? null,
      file: ctx.file ?? null,
      inputs,
    });
    if (r?.url) showLink(cmd.name, `Open ${cmd.name}`, r.url);
    else if (r) repo.say(`Ran ${cmd.name}. Its output is in the activity panel.`);
  };
  if (!fields.length && !cmd.confirm) {
    void go({});
    return;
  }
  repo.ask({
    title: cmd.name,
    fields: [
      ...fields,
      ...(cmd.run ? ([{ kind: 'code', id: 'cmd', label: 'Runs', text: cmd.run }] as Field[]) : []),
      ...(cmd.url ? ([{ kind: 'code', id: 'url', label: 'Opens', text: cmd.url }] as Field[]) : []),
    ],
    submit: () => (cmd.url ? `Open ${cmd.name}` : `Run ${cmd.name}`),
    run: async (v) => {
      await go(v);
    },
  });
}

/** Shows the repo's command file and asks to trust exactly that content. */
export function trustCommands(): void {
  const c = repo.commands;
  if (!c?.repo_text || !c.repo_hash) return;
  const hash = c.repo_hash;
  repo.ask({
    title: `This repo offers ${plural(c.repo.length, 'command')}`,
    fields: [
      {
        kind: 'note',
        id: 'why',
        tone: 'warn',
        text: 'They run on your machine, in this repo, as you. Read them first; Braid asks again whenever the file changes.',
      },
      { kind: 'code', id: 'file', label: c.repo_file ?? '.braid/commands.toml', text: c.repo_text },
    ],
    submit: () => 'Trust these commands',
    run: async () => {
      await repo.write('Trust commands', 'commands/trust', { hash }, `Trusted ${plural(c.repo.length, 'command')} from this repo.`);
    },
  });
}

/** How to add your own commands. */
export function commandsHelp(): void {
  const file = repo.commands?.user_file ?? '~/.braid/commands.toml';
  const errors = repo.commands?.errors ?? [];
  repo.ask({
    title: 'Your own commands',
    fields: [
      ...(errors.length
        ? ([
            { kind: 'note', id: 'errors', tone: 'crit', text: `Braid couldn’t read ${plural(errors.length, 'command')}. Fix these, then they show up:` },
            { kind: 'code', id: 'error-list', label: 'Problems', text: errors.join('\n') },
          ] as Field[])
        : []),
      { kind: 'note', id: 'where', text: `Add commands to ${file}. Braid reads it again when it changes.` },
      {
        kind: 'code',
        id: 'example',
        label: 'For example',
        text: [
          '[[command]]',
          'name = "Run the tests"',
          'run = "pnpm test"',
          'on = "repo"',
          '',
          '[[command]]',
          'name = "Open the commit on GitHub"',
          'url = "https://github.com/acme/web/commit/${sha}"',
          'on = "commit"',
          '',
          '[[command]]',
          'name = "Deploy a branch"',
          'run = "./deploy.sh ${branch} ${input:env}"',
          'on = "branch"',
          'confirm = true',
          '[[command.input]]',
          'id = "env"',
          'label = "Environment"',
          'kind = "choice"',
          'options = ["staging", "production"]',
        ].join('\n'),
      },
      { kind: 'note', id: 'vars', text: 'Variables: ${repo} ${root} ${branch} ${sha} ${file} ${remote} and ${input:<id>}.' },
    ],
    submit: () => 'Done',
    run: async () => {},
  });
}

// Branches and stashes --------------------------------------------------------

/** Branches merged into the default branch, or whose upstream is gone:
 * pick which to delete. */
export async function cleanUpBranches(): Promise<void> {
  const a = repo.api;
  if (!a) return;
  const into = repo.defaultBranch;
  let st;
  try {
    st = await a.stale(into);
  } catch (e) {
    repo.problem = failure(e);
    return;
  }
  const choices = staleChoices(st, repo.state?.head.branch ?? null);
  if (!choices.length) {
    repo.say(`No branches are merged into ${st.into} or have lost their upstream.`);
    return;
  }
  repo.ask({
    title: 'Clean up branches',
    fields: [
      { kind: 'note', id: 'what', text: `Merged into ${st.into}, or their upstream is gone. Braid asks again before deleting commits that no other branch has.` },
      ...choices.map(
        (c): Field => ({
          kind: 'check',
          id: `b:${c.name}`,
          label: c.kind === 'merged' ? `${c.name} (merged)` : `${c.name} (upstream gone)`,
          value: c.checked,
        }),
      ),
    ],
    submit: (v) => {
      const n = choices.filter((c) => b(v, `b:${c.name}`)).length;
      return n ? `Delete ${plural(n, 'branch', 'branches')}` : 'Delete nothing';
    },
    danger: true,
    run: async (v) => {
      const names = choices.filter((c) => b(v, `b:${c.name}`)).map((c) => c.name);
      if (names.length) await act.deleteNamed(names);
    },
  });
}

export function renameStash(index: number, message: string): void {
  repo.ask({
    title: `Rename stash@{${index}}`,
    fields: [{ kind: 'text', id: 'message', label: 'Message', value: message, validate: (v) => (v.trim() ? null : 'Give it a message.') }],
    submit: () => 'Rename',
    run: async (v) => {
      await repo.write('Rename stash', 'stash/rename', { index, message: s(v, 'message').trim() }, 'Renamed the stash. It’s at the top of the list now.');
    },
  });
}

/** A new, empty repo in a folder; inside the workspace it joins the map. */
export function createRepo(): void {
  const root = app.workspace?.root ?? '';
  repo.ask({
    title: 'Create a repository',
    fields: [
      {
        kind: 'text',
        id: 'path',
        label: 'Folder',
        value: root ? `${root}/` : '',
        mono: true,
        help: 'Braid makes the folder if it doesn’t exist. Inside this workspace, the new repo joins the map.',
        validate: (v) => (v.trim().startsWith('/') || v.trim().startsWith('~') ? null : 'Give the folder’s full path.'),
      },
    ],
    submit: () => 'Create the repository',
    run: async (v) => {
      try {
        const r = await initRepo({ path: s(v, 'path').trim(), ws: app.ws ?? undefined });
        repo.say(r.added ? `Created a repository at ${r.path}; it’s on the map now.` : `Created a repository at ${r.path}.`);
        if (r.added) app.workspaces = await api<WorkspaceInfo[]>('/v1/workspaces');
      } catch (e) {
        repo.problem = failure(e);
      }
    },
  });
}

// Pull requests -----------------------------------------------------------------

/** What stops pull requests from working, in words, or null. */
export function forgeProblem(): string | null {
  const f = repo.forge;
  if (!f || !f.kind || f.kind === 'other' || !f.cli) {
    return 'Pull requests need a GitHub or GitLab remote. Add one, then try again.';
  }
  const tool = f.cli === 'gh' ? 'the GitHub CLI (gh)' : 'the GitLab CLI (glab)';
  if (!f.installed) return `Install ${tool}, then run ${f.cli} auth login. Braid uses it with your own account.`;
  if (f.signed_in === false) return `Sign in with ${f.cli} auth login, then try again.`;
  return null;
}

export const prWord = (): string => (repo.forge?.kind === 'gitlab' ? 'merge request' : 'pull request');

export function showPullRequests(): void {
  repo.mode = 'prs';
}

/** A link dialog after something made a URL (a PR, a URL command). */
export function showLink(title: string, label: string, url: string): void {
  repo.ask({
    title,
    fields: [
      { kind: 'link', id: 'url', label, url },
      { kind: 'code', id: 'raw', label: 'Address', text: url },
    ],
    submit: () => 'Done',
    run: async () => {},
  });
}

export function createPullRequest(head: string | null = null): void {
  const why = forgeProblem();
  if (why) {
    repo.say(why);
    return;
  }
  const branch = head ?? repo.state?.head.branch ?? null;
  if (!branch) {
    repo.say(`Check out a branch first: a ${prWord()} is made from one.`);
    return;
  }
  const tip = repo.refs?.branches.find((x) => x.name === branch);
  const remoteBranches = repo.refs?.remotes.flatMap((r) => r.branches.map((x) => x.name)) ?? [];
  const bases = [...new Set([repo.defaultBranch, ...remoteBranches, ...(repo.refs?.branches.map((x) => x.name) ?? [])])].filter(
    (n) => n !== branch,
  );
  const word = prWord();
  repo.ask({
    title: `Create a ${word}`,
    fields: [
      { kind: 'text', id: 'title', label: 'Title', value: tip?.subject ?? '', validate: (v) => (v.trim() ? null : 'Give it a title.') },
      { kind: 'textarea', id: 'body', label: 'Description', value: '', rows: 5 },
      {
        kind: 'select',
        id: 'base',
        label: 'Into',
        value: bases.includes(repo.defaultBranch) ? repo.defaultBranch : (bases[0] ?? ''),
        options: bases.map((x) => ({ value: x, label: x })),
      },
      { kind: 'check', id: 'draft', label: 'Open it as a draft', value: false },
      {
        kind: 'note',
        id: 'push',
        text:
          tip && !tip.upstream
            ? `${branch} isn’t on the remote yet: push it first, or the ${word} can’t be made.`
            : tip && tip.ahead
              ? `${plural(tip.ahead, 'commit')} on ${branch} aren’t pushed yet; the ${word} shows what’s on the remote.`
              : '',
        tone: tip && !tip.upstream ? 'warn' : undefined,
      },
    ],
    submit: (v) => `Create ${word}: ${branch} into ${s(v, 'base')}`,
    run: async (v) => {
      const r = await repo.write(`Create ${word}`, 'pr/create', {
        title: s(v, 'title').trim(),
        body: s(v, 'body'),
        base: s(v, 'base'),
        head: branch,
        draft: b(v, 'draft'),
      });
      if (r?.url) showLink(`Created a ${word}`, `Open the ${word} in the browser`, r.url);
      return r ? undefined : false;
    },
  });
}

export function checkoutPullRequest(n: number): void {
  void repo.write(`Check out #${n}`, 'pr/checkout', { number: n }, `Checked out #${n}.`);
}

// AI, through the person's agent ------------------------------------------------

export const installedAgents = (): { id: AgentId; name: string }[] =>
  repo.agents.filter((a) => a.installed).map((a) => ({ id: a.id, name: a.name }));

const agentName = (id: AgentId): string => repo.agents.find((a) => a.id === id)?.name ?? (id === 'claude' ? 'Claude Code' : 'Codex');

/** The activity braidd started for an AI step that's running, to cancel. */
export function runningSince(since: number): string | null {
  const a = app.activities.find((x) => x.state === 'running' && x.repo === app.repo && x.started >= since - 2000);
  return a?.id ?? null;
}

export async function cancelSince(since: number): Promise<void> {
  const id = runningSince(since);
  if (!id) return;
  try {
    await cancelActivity(id);
  } catch (e) {
    repo.problem = failure(e);
  }
}

/** A commit message from the agent, for the person to edit; null when it
 * failed or was cancelled (the problem says why). */
export async function aiMessage(agent: AgentId, amend: boolean): Promise<string | null> {
  const a = repo.api;
  if (!a) return null;
  try {
    const r = await a.aiMessage(agent, amend);
    return r.message.trim() || null;
  } catch (e) {
    repo.problem = failure(e);
    return null;
  }
}

/** Reviews a branch against where it forked, in a panel. */
export async function aiReview(agent: AgentId, branch: string | null = null): Promise<void> {
  const a = repo.api;
  if (!a) return;
  const name = agentName(agent);
  const what = branch ?? repo.state?.head.branch ?? short(repo.state?.head.sha);
  const started = Date.now();
  repo.panel = { kind: 'review', title: `${name}’s review of ${what}`, text: null, error: null, started };
  try {
    const r = await a.aiReview(agent, null, branch);
    const p = repo.panel;
    if (p?.kind === 'review' && p.started === started) repo.panel = { ...p, text: r.review.trim() || 'The agent had nothing to say.' };
  } catch (e) {
    const p = repo.panel;
    if (p?.kind === 'review' && p.started === started) repo.panel = { ...p, error: failure(e).message };
  }
}

/** For the palette and menus: one entry per installed agent. */
export function reviewItems(branch: string | null = null): { label: string; run: () => void }[] {
  return installedAgents().map((ag) => ({
    label: `Review ${branch ?? 'this branch'} with ${ag.name}`,
    run: () => void aiReview(ag.id, branch),
  }));
}

// Drag a branch onto another ----------------------------------------------------

/** The menu for dropping `x` on `y`, or a word on why nothing can happen. */
export function dropMenu(x: Dragged, y: DropTarget, at: { x: number; y: number }): void {
  const { choices, reason } = dropChoices(x, y);
  if (!choices.length) {
    if (reason) repo.say(reason);
    return;
  }
  repo.openMenu(
    `Drop ${x.name} on ${y.name}`,
    choices.map((c) => ({ label: c.label, run: () => void dropRun(c.action, x.name, y.name) })),
    at,
  );
}

/** Carries out a drop: the merge and rebase dialogs show what will happen
 * (conflict prediction included) before anything does. False when it
 * didn't get that far. */
export async function dropRun(action: DropAction, x: string, y: string): Promise<boolean> {
  switch (action) {
    case 'merge':
      act.merge(x);
      return true;
    case 'rebase':
      act.rebaseOnto(x);
      return true;
    case 'checkout-merge':
    case 'checkout-rebase': {
      const r = await repo.write('Check out', 'checkout', { rev: y }, `On ${y} now.`);
      if (!r || repo.state?.head.branch !== y) return false;
      if (action === 'checkout-merge') act.merge(x);
      else act.rebaseOnto(x);
      return true;
    }
    case 'ff':
      return !!(await repo.write('Fast-forward', 'branch/ff', { branch: y, to: x }, `Fast-forwarded ${y} to ${x}.`));
  }
}

/** Every drop, by keyboard: which branch, onto which other one, and what to
 * do with them. Either can be filled in already. */
export function bring(from: string | null, onto: string | null = null): void {
  const all = repo.refs?.branches ?? [];
  const free = all.filter((x) => !x.worktree && x.name !== from);
  const first = free.find((x) => x.name === onto) ?? free.find((x) => x.current) ?? free.find((x) => x.name === repo.defaultBranch) ?? free[0];
  if (!first) {
    repo.say(from ? `There is no other branch to bring ${from} to in this checkout.` : 'There is no branch to bring another to in this checkout.');
    return;
  }
  const to = (v: Values) => all.find((x) => x.name === s(v, 'to')) ?? first;
  const action = (v: Values): DropAction => {
    const how = s(v, 'how');
    if (how === 'ff') return 'ff';
    return `${to(v).current ? '' : 'checkout-'}${how}` as DropAction;
  };
  repo.ask({
    title: from ? `Bring ${from} to another branch` : `Bring another branch to ${first.name}`,
    fields: [
      {
        kind: 'text',
        id: 'from',
        label: 'Bring',
        value: from ?? '',
        mono: true,
        list: [...all.map((x) => x.name), ...(repo.refs?.remotes.flatMap((r) => r.branches.map((x) => x.full)) ?? [])],
        validate: (v, vals) => (!v.trim() ? 'Name a branch.' : v.trim() === s(vals, 'to') ? 'Choose two different branches.' : null),
      },
      { kind: 'select', id: 'to', label: 'To', value: first.name, options: free.map((x) => ({ value: x.name, label: x.current ? `${x.name} (checked out)` : x.name })) },
      {
        kind: 'select',
        id: 'how',
        label: 'How',
        value: 'merge',
        options: [
          { value: 'merge', label: 'Merge it in' },
          { value: 'rebase', label: 'Rebase the branch onto it' },
          { value: 'ff', label: 'Fast-forward the branch to it' },
        ],
      },
      {
        kind: 'note',
        id: 'what',
        text: (v) => {
          const [x, y] = [s(v, 'from').trim() || '…', to(v)];
          if (s(v, 'how') === 'ff') return `${y.name} moves up to ${x}, without a new commit. It’s refused if ${y.name} has commits ${x} doesn’t.`;
          const next = s(v, 'how') === 'merge' ? `merging ${x} into ${y.name}` : `rebasing ${y.name} onto ${x}`;
          return `${y.current ? 'You' : `Braid checks out ${y.name}, then you`} choose how ${next} goes, and see whether it conflicts, before anything is changed.`;
        },
      },
    ],
    submit: (v) => {
      if (s(v, 'how') === 'ff') return `Fast-forward ${to(v).name}`;
      return `${to(v).current ? '' : `Check out ${to(v).name} and `}${to(v).current ? 'Choose' : 'choose'} the ${s(v, 'how')}`;
    },
    run: async (v) => dropRun(action(v), s(v, 'from').trim(), to(v).name),
  });
}

// Ignore-file templates ---------------------------------------------------------

/** Picks an ignore-file template and adds the lines the file doesn’t have. */
export async function addIgnoreTemplate(): Promise<void> {
  const a = repo.api;
  if (!a) return;
  let templates;
  let gitignore = '';
  try {
    [templates, gitignore] = await Promise.all([
      a.ignoreTemplates().then((r) => r.templates),
      a.text('WORK', '.gitignore').catch(() => ''),
    ]);
  } catch (e) {
    repo.problem = failure(e);
    return;
  }
  if (!templates.length) {
    repo.say('This braidd offers no ignore templates.');
    return;
  }
  const list = templates;
  const pick = (v: Values) => findTemplate(list, s(v, 'template')) ?? filterTemplates(list, s(v, 'template'))[0] ?? null;
  const adding = (v: Values): string[] => {
    const t = pick(v);
    if (!t) return [];
    return s(v, 'where') === 'exclude' ? newLines(t.lines, '') : newLines(t.lines, gitignore);
  };
  repo.ask({
    title: 'Add an ignore template',
    fields: [
      {
        kind: 'text',
        id: 'template',
        label: 'Template',
        value: '',
        placeholder: list.slice(0, 3).map((t) => t.name).join(', ') + '…',
        list: list.map((t) => t.name),
        help: `Type to filter ${plural(list.length, 'template')}.`,
        validate: (v) => (pick({ template: v }) ? null : 'Choose one of the templates.'),
      },
      {
        kind: 'select',
        id: 'where',
        label: 'Add to',
        value: 'gitignore',
        options: [
          { value: 'gitignore', label: '.gitignore (shared with everyone)' },
          { value: 'exclude', label: 'This checkout only (.git/info/exclude)' },
        ],
      },
      {
        kind: 'note',
        id: 'what',
        text: (v) => {
          const t = pick(v);
          if (!t) return 'Choose a template to see what it adds.';
          const n = adding(v).length;
          if (s(v, 'where') === 'exclude') return `${t.name}: ${plural(n, 'pattern')}. Any already in the file are skipped.`;
          return n ? `${t.name} adds ${plural(n, 'pattern')} .gitignore doesn’t have yet.` : `.gitignore already has every pattern in ${t.name}.`;
        },
      },
      { kind: 'code', id: 'preview', label: 'Patterns it adds', text: (v) => adding(v).join('\n') || '—' },
    ],
    submit: (v) => {
      const t = pick(v);
      const n = adding(v).length;
      return t ? `Add ${plural(n, 'pattern')} from ${t.name}` : 'Add the template';
    },
    run: async (v) => {
      const t = pick(v);
      if (!t) return false;
      const n = adding(v).length;
      await repo.write(
        'Add an ignore template',
        'ignore/template',
        { id: t.id, where: s(v, 'where') || 'gitignore' },
        n ? `Added ${plural(n, 'pattern')} from ${t.name}.` : `${t.name} was already there.`,
      );
    },
  });
}
