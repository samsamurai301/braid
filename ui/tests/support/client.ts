// The Repository view without a browser: the real store, menus, actions and
// dialogs, over a fetch that answers as braidd would and keeps what it was
// sent. A test picks a menu item, fills the dialog it opens and presses its
// button, then reads the request braidd got.

import { app } from '../../src/lib/app.svelte.ts';
import { RepoApi } from '../../src/lib/repo/api.ts';
import { initialValues, invalid, type DialogSpec, type Field, type Values } from '../../src/lib/repo/dialogs.ts';
import { defaultQuery, repo, type MenuItem } from '../../src/lib/repo/store.svelte.ts';
import type { Branch, LogCommit, Refs, Remote, RepoState, Tag } from '../../src/lib/repo/types.ts';

export function state(over: Partial<RepoState> = {}): RepoState {
  return {
    root: '/w/web',
    head: { branch: 'main', sha: 'abcdef1234', detached: false, unborn: false },
    upstream: null,
    op: null,
    counts: { staged: 0, unstaged: 0, untracked: 0, conflicted: 0 },
    stashes: 0,
    ...over,
  };
}

export const commit = (sha: string, parents: string[] = [], over: Partial<LogCommit> = {}): LogCommit => ({
  sha,
  parents,
  author: 'A',
  email: 'a@x',
  time: 0,
  subject: `Subject of ${sha}`,
  refs: [],
  ai: false,
  ...over,
});

export const branch = (name: string, sha: string, over: Partial<Branch> = {}): Branch => ({
  name,
  sha,
  current: false,
  upstream: null,
  ahead: 0,
  behind: 0,
  gone: false,
  worktree: null,
  subject: '',
  time: 0,
  ...over,
});

export const remote = (name: string, branches: string[] = []): Remote => ({
  name,
  fetch_url: `https://example.com/${name}.git`,
  push_url: `https://example.com/${name}.git`,
  branches: branches.map((b) => ({ remote: name, name: b, full: `${name}/${b}`, sha: 'f00', time: 0 })),
});

export const refs = (over: Partial<Refs> = {}): Refs => ({
  head: 'main',
  default_branch: 'main',
  branches: [branch('main', 'abcdef1234', { current: true })],
  remotes: [],
  tags: [] as Tag[],
  stashes: [],
  worktrees: [],
  submodules: [],
  ...over,
});

interface Sent {
  activity: string | undefined;
  path: string;
  body: Record<string, unknown>;
}

type Answer = { status?: number; body: unknown };
type Answering = (body: Record<string, unknown>) => Answer | Promise<Answer>;

class Client {
  private posts: Sent[] = [];
  /** Every read's path and query, in order. */
  asked: string[] = [];
  private answers = new Map<string, Answering>();
  private fixtures: { state: RepoState; refs: Refs; log: LogCommit[] } = { state: state(), refs: refs(), log: [] };

  /** Shows a repo in this state. */
  show(over: { state?: Partial<RepoState>; refs?: Partial<Refs>; log?: LogCommit[] } = {}): void {
    this.fixtures = { state: state(over.state), refs: refs(over.refs), log: over.log ?? [] };
    this.posts = [];
    this.asked = [];
    this.answers.clear();
    globalThis.fetch = (url, init) => this.answer(String(url), init);
    app.ws = 'ws';
    app.repo = 'web';
    repo.api = new RepoApi('ws', 'web');
    repo.key = 'ws/web/';
    repo.state = this.fixtures.state;
    repo.refs = this.fixtures.refs;
    repo.log = { commits: this.fixtures.log, graph: null, width: 0, more: false, skip: 0, found: null, push: [], pull: [] };
    repo.query = defaultQuery();
    repo.selected = null;
    repo.picked = [];
    repo.dialog = null;
    repo.rebase = null;
    repo.problem = null;
    repo.notice = null;
    repo.menu = null;
    repo.panel = null;
    repo.busy = null;
    repo.forge = null;
    repo.lfs = null;
    repo.flow = null;
    repo.commands = null;
    repo.mode = 'history';
  }

  /** What a write did to the repo: the next read sees it. */
  now(over: { state?: Partial<RepoState>; refs?: Partial<Refs> }): void {
    this.fixtures = { ...this.fixtures, state: { ...this.fixtures.state, ...over.state }, refs: { ...this.fixtures.refs, ...over.refs } };
  }

  /** What a path answers from now on. */
  on(path: string, answer: Answer | Answering): void {
    this.answers.set(path, typeof answer === 'function' ? answer : () => answer);
  }

  private async answer(url: string, init?: RequestInit): Promise<Response> {
    const at = new URL(url, 'http://127.0.0.1:7471');
    const path = at.pathname.replace('/v1/repos/ws/web/', '');
    const post = init?.method === 'POST';
    const body = post && init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
    const activity = new Headers(init?.headers).get('x-braid-activity') ?? undefined;
    if (post) this.posts.push({ path, body, activity });
    else this.asked.push(path + at.search);
    const custom = this.answers.get(path);
    const reads: Record<string, unknown> = {
      state: this.fixtures.state,
      status: { files: [] },
      refs: this.fixtures.refs,
      log: { commits: this.fixtures.log, graph: null, width: 0, more: false, skip: 0, found: null, push: [], pull: [] },
      undo: [],
    };
    const a: Answer = custom
      ? await custom(body)
      : post
        ? { body: { ok: true, activity: 'a1' } }
        : path in reads
          ? { body: reads[path] }
          : { status: 404, body: { error: `The test has no answer for ${path}.` } };
    return new Response(JSON.stringify(a.body), { status: a.status ?? 200, headers: { 'content-type': 'application/json' } });
  }

  /** Every write, in order: its path after the repo's own, and its body. */
  get sent(): { path: string; body: Record<string, unknown> }[] {
    return this.posts.map(({ path, body }) => ({ path, body }));
  }

  /** The ID the client gave each write's activity. */
  get activities(): (string | undefined)[] {
    return this.posts.map((p) => p.activity);
  }

  /** The labels a menu offers. */
  labels(items: MenuItem[]): string[] {
    return items.flatMap((i) => ('label' in i ? [i.label] : []));
  }

  /** Picks a menu item by its words, as a person would: it must be there
   * and not greyed out. */
  pick(items: MenuItem[], label: string): void {
    const item = items.find((i) => 'label' in i && i.label === label);
    if (!item || !('label' in item)) throw new Error(`No “${label}” among: ${this.labels(items).join(', ')}`);
    if (item.disabled) throw new Error(`“${label}” is greyed out`);
    item.run();
  }

  get dialog(): DialogSpec {
    if (!repo.dialog) throw new Error(`No dialog is open. ${repo.problem?.message ?? repo.notice ?? ''}`);
    return repo.dialog;
  }

  field(id: string): Field | undefined {
    return this.dialog.fields.find((f) => f.id === id);
  }

  /** The dialog's values, with some of them changed by the person. */
  values(over: Values = {}): Values {
    for (const id of Object.keys(over)) if (!this.field(id)) throw new Error(`The dialog has no field ${id}`);
    return { ...initialValues(this.dialog.fields), ...over };
  }

  /** The words above the button: every note, as shown for these values. */
  words(over: Values = {}): string {
    const v = this.values(over);
    return this.dialog.fields.flatMap((f) => (f.kind === 'note' ? [typeof f.text === 'function' ? f.text(v) : f.text] : [])).join('\n');
  }

  button(over: Values = {}): string {
    return this.dialog.submit(this.values(over));
  }

  /** Presses the dialog's button and waits until it's done. Closes it, as
   * the dialog itself does, unless it stays open or another one took its
   * place. */
  async submit(over: Values = {}): Promise<void> {
    const spec = this.dialog;
    const v = this.values(over);
    const why = invalid(spec.fields, v);
    if (why) throw new Error(`The dialog refuses: ${why}`);
    if ((await spec.run(v)) !== false && repo.dialog === spec) repo.dialog = null;
  }
}

export const client = new Client();
