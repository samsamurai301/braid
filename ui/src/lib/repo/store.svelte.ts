// The Repository view's state: which repo, what braidd last said about it,
// what the person is looking at, and the write helper every action uses.

import { app } from '../app.svelte.ts';
import { aiAgents, cancelActivity, failure, newActivity, RepoApi } from './api.ts';
import { collapseKey, collapseParam, NO_COLLAPSE, parseCollapse, toggleCollapse, type Collapse } from './collapse.ts';
import { clampSplit, COLUMNS_KEY, parseColumns, parseSplit, SPLIT_KEY, type Columns } from './columns.ts';
import type { Values } from './dialogs.ts';
import { draftKey, NO_DRAFT, parseDraft, type Draft } from './message.ts';
import type { DialogSpec } from './dialogs.ts';
import type { LineSpot } from './lines.ts';
import { knownRefs, parseShown, pruneShown, setShown, shownKey, type Shown } from './shown.ts';
import { plural, short, stopText } from './text.ts';
import type {
  AiAgent,
  Commands,
  Flow,
  Forge,
  Lfs,
  Whitespace,
  FileStatus,
  Log,
  LogQuery,
  Problem,
  Refs,
  RepoState,
  UndoEntry,
  WriteResult,
} from './types.ts';

export type MenuItem =
  | { label: string; run: () => void; danger?: boolean; disabled?: boolean; hint?: string }
  | { separator: true };

export type Mode = 'changes' | 'history' | 'blame' | 'file' | 'reflog' | 'conflict' | 'stash' | 'prs' | 'stats';

/** A side panel over the view: LFS locks, what can be undone, one tag, or
 * an agent's review. */
export type Panel =
  | { kind: 'locks' }
  | { kind: 'undo' }
  | { kind: 'tag'; name: string }
  | { kind: 'review'; title: string; text: string | null; error: string | null; activity: string };

export interface CompareSide {
  /** What was named, so a branch that moves is followed. */
  rev: string;
  sha: string;
  name: string;
}

/** Two revisions side by side, or one and the files on disk (`to` null). */
export interface Compare {
  from: CompareSide;
  to: CompareSide | null;
  onlyFrom: number;
  onlyTo: number;
}

export const defaultQuery = (): LogQuery => ({
  limit: 500,
  order: 'topo',
  scope: 'all',
  refs: [],
  hide: [],
  first_parent: false,
  reflog: false,
  at: '',
  q: '',
  author: '',
  path: '',
  content: '',
});

export function loadPref(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

export function savePref(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Not remembered.
  }
}

const PAGE = 500;
const MAX = 5000;
/** How long an action waits for a write that is nearly done, in ms. */
const PATIENCE = 400;

class RepoStore {
  api = $state<RepoApi | null>(null);
  key = $state('');
  state = $state.raw<RepoState | null>(null);
  files = $state.raw<FileStatus[]>([]);
  refs = $state.raw<Refs | null>(null);
  log = $state.raw<Log | null>(null);
  logLoading = $state(false);
  query = $state<LogQuery>(defaultQuery());
  mode = $state<Mode>('history');
  /** The commit picked in the list. */
  selected = $state<string | null>(null);
  /** Commits picked together (shift or ⌘ click): two compare, more
   * cherry-pick or revert together. Always includes `selected`. */
  picked = $state<string[]>([]);
  /** What the history view compares, when it was asked to by name. */
  compare = $state.raw<Compare | null>(null);
  /** The open context menu. */
  menu = $state<{ x: number; y: number; label: string; items: MenuItem[] } | null>(null);
  /** The file blame or file history shows, and blame's revision. */
  path = $state<string | null>(null);
  rev = $state<string | null>(null);
  /** The file picked in Local changes, and which side of it. */
  change = $state<{ path: string; from: 'work' | 'index' } | null>(null);
  /** The commit message being written, kept per checkout. */
  draft = $state<Draft>({ ...NO_DRAFT });
  stash = $state<number | null>(null);
  /** Whether that stash is compared with the files on disk. */
  stashOnDisk = $state(false);
  /** The title of the write running now, and its activity's ID. */
  busy = $state<string | null>(null);
  running = $state<string | null>(null);
  problem = $state<Problem | null>(null);
  notice = $state<string | null>(null);
  dialog = $state<DialogSpec | null>(null);
  /** Interactive rebase onto this revision (null: from the first commit), with a label for it, and
   * whether other branches move along (to start with). */
  rebase = $state<{ onto: string | null; label: string; moveBranches?: boolean } | null>(null);
  activityOpen = $state(false);
  /** Commit shown in the quick-look popover. */
  quickLook = $state<string | null>(null);
  /** Bumps whenever braidd may have changed something: views that load
   * their own data (details, diffs, blame) read it to fetch again. */
  version = $state(0);
  loadError = $state<string | null>(null);
  /** Marks for spaces, tabs and line ends in diffs. */
  marks = $state(loadPref('braid.diff-marks') === '1');
  /** How diffs are shown, remembered. */
  diffLayout = $state<'inline' | 'split'>(loadPref('braid.diff-layout') === 'split' ? 'split' : 'inline');
  ws = $state<Whitespace>('none');
  context = $state(3);
  /** Line history: the lines whose commits file history shows, and the
   * version they were counted in. */
  lines = $state.raw<LineSpot | null>(null);
  /** The forge behind the repo, LFS, Git Flow and custom commands: null
   * until braidd answers (or when it can't). */
  forge = $state.raw<Forge | null>(null);
  lfs = $state.raw<Lfs | null>(null);
  flow = $state.raw<Flow | null>(null);
  commands = $state.raw<Commands | null>(null);
  /** Agent CLIs on this machine, for AI steps. */
  agents = $state.raw<AiAgent[]>([]);
  panel = $state<Panel | null>(null);
  /** The commit list's columns, and its share of the height: remembered. */
  columns = $state.raw<Columns>(parseColumns(loadPref(COLUMNS_KEY)));
  split = $state(parseSplit(loadPref(SPLIT_KEY)));
  /** Merges whose side is collapsed in the graph, remembered per repo. */
  collapse = $state.raw<Collapse>(NO_COLLAPSE);
  /** The picker of the graph's branches is open. */
  choosing = $state(false);
  private agentsAsked = false;

  private noticeTimer: ReturnType<typeof setTimeout> | null = null;
  private pulseTimer: ReturnType<typeof setTimeout> | null = null;
  /** The newest thing started, until the view shows what it did; null
   * when the view is up to date with it. */
  private going: Promise<unknown> | null = null;
  /** The repo whose first load is done. */
  private loaded = '';
  private seq = 0;

  get repoName(): string {
    return app.workspace?.repos.find((r) => r.id === this.api?.repo)?.name ?? 'repo';
  }

  /** Shows a repo (or one of its worktrees); keeps everything when it's
   * the one already shown. */
  open(ws: string, repo: string, wt: string | null): void {
    const key = `${ws}/${repo}/${wt ?? ''}`;
    if (key === this.key) return;
    this.key = key;
    this.loaded = '';
    this.api = new RepoApi(ws, repo, wt);
    this.state = null;
    this.files = [];
    this.refs = null;
    this.log = null;
    this.query = { ...defaultQuery(), ...parseShown(loadPref(shownKey(repo))) };
    this.choosing = false;
    this.selected = null;
    this.picked = [];
    this.compare = null;
    this.menu = null;
    this.path = null;
    this.rev = null;
    this.change = null;
    this.draft = parseDraft(loadPref(draftKey(key)));
    this.stash = null;
    this.problem = null;
    this.dialog = null;
    this.rebase = null;
    this.quickLook = null;
    this.loadError = null;
    this.mode = 'history';
    this.lines = null;
    this.forge = null;
    this.lfs = null;
    this.flow = null;
    this.commands = null;
    this.panel = null;
    this.collapse = parseCollapse(loadPref(collapseKey(this.collapseId)));
    this.track(this.refresh());
    if (!this.agentsAsked) {
      this.agentsAsked = true;
      aiAgents()
        .then((r) => (this.agents = r.agents))
        .catch(() => (this.agents = []));
    }
  }

  close(): void {
    this.key = '';
    this.api = null;
  }

  /** Fetches state, status, refs and the log again. */
  async refresh(parts: ('state' | 'status' | 'refs' | 'log')[] = ['state', 'status', 'refs', 'log']): Promise<void> {
    const api = this.api;
    if (!api) return;
    const key = this.key;
    const jobs: Promise<void>[] = [];
    if (parts.includes('state'))
      jobs.push(
        api.state().then((s) => {
          if (this.key === key) this.state = s;
        }),
      );
    if (parts.includes('status'))
      jobs.push(
        api.status().then((s) => {
          if (this.key === key) this.files = s.files;
        }),
      );
    if (parts.includes('refs'))
      jobs.push(
        api.refs().then((r) => {
          if (this.key !== key) return;
          this.refs = r;
          const now = this.shown;
          const next = pruneShown(now, r);
          if (next !== now) this.setQuery(next);
        }),
      );
    if (parts.includes('log')) jobs.push(this.loadLog());
    if (this.compare) jobs.push(this.recompare(api, this.compare));
    const results = await Promise.allSettled(jobs);
    const bad = results.find((r) => r.status === 'rejected');
    if (this.key !== key) return;
    // After the parts that fill the view, which would wait for them: a
    // browser asks one place six things at a time.
    if (parts.includes('refs')) this.loadExtras(api, key);
    this.loadError = bad && bad.status === 'rejected' ? failure(bad.reason).message : null;
    // What opened with the repo has just been read: only what comes after
    // may have changed it.
    if (this.loaded === key) this.version++;
    else this.loaded = key;
  }

  /** The forge, LFS, Git Flow and commands. Each fails quietly: a daemon
   * without them, or a repo without a forge, just shows less. */
  private loadExtras(api: RepoApi, key: string): void {
    const keep = <T>(p: Promise<T>, set: (v: T | null) => void): void => {
      p.then(
        (v) => {
          if (this.key === key) set(v);
        },
        () => {
          if (this.key === key) set(null);
        },
      );
    };
    keep(api.forge(), (v) => (this.forge = v));
    keep(api.lfs(), (v) => (this.lfs = v));
    keep(api.flow(), (v) => (this.flow = v));
    keep(api.commands(), (v) => (this.commands = v));
  }

  /** A `repo` frame or a regained focus: fetch again, once per burst. */
  pulse(parts?: ('state' | 'status' | 'refs' | 'log')[]): void {
    if (this.pulseTimer) clearTimeout(this.pulseTimer);
    this.pulseTimer = setTimeout(() => void this.refresh(parts), 150);
  }

  async loadLog(more = false): Promise<void> {
    const api = this.api;
    if (!api) return;
    if (more) {
      if (!this.log?.more || this.query.limit >= MAX) return;
      const have = Math.max(this.query.limit, this.log.commits.length);
      this.query = { ...this.query, limit: Math.min(MAX, have + PAGE) };
    }
    const mine = ++this.seq;
    const key = this.key;
    this.logLoading = true;
    try {
      const log = await api.log(this.query, collapseParam(this.collapse));
      if (mine !== this.seq || key !== this.key) return;
      this.log = log;
      // A SHA in the search picks its commit, once: the next refresh
      // leaves the person where they went from there.
      if (log.found && this.query.q && this.query.at !== log.found) {
        this.query = { ...this.query, at: log.found };
        this.compare = null;
        this.selected = log.found;
        this.picked = [log.found];
      } else if (!this.selected && !this.compare && log.graph) {
        // Just opened: start at the commit the person is on. (A list
        // without a graph is a search's answer.)
        const at = log.commits.find((c) => c.refs.some((r) => r.current)) ?? log.commits[0];
        this.selected = at?.sha ?? null;
        this.picked = at ? [at.sha] : [];
      }
    } finally {
      if (mine === this.seq) this.logLoading = false;
    }
  }

  /** Which repo (and worktree) a collapse choice belongs to. */
  private get collapseId(): string {
    return this.key.split('/').slice(1).join('/');
  }

  /** Collapses or expands the merges, keeps the choice, and fetches the
   * log again. */
  setCollapse(c: Collapse): void {
    this.collapse = c;
    savePref(collapseKey(this.collapseId), JSON.stringify(c));
    void this.loadLog().catch((e: unknown) => (this.loadError = failure(e).message));
  }

  /** Keeps the message being written, or drops it. */
  saveDraft(keep: boolean): void {
    const { subject, body, amend } = this.draft;
    savePref(draftKey(this.key), keep ? JSON.stringify({ subject, body, amend }) : '');
  }

  setMarks(on: boolean): void {
    this.marks = on;
    savePref('braid.diff-marks', on ? '1' : '');
  }

  setColumns(c: Columns): void {
    this.columns = c;
    savePref(COLUMNS_KEY, JSON.stringify(c));
  }

  setSplit(v: number): void {
    this.split = clampSplit(v);
    savePref(SPLIT_KEY, String(Math.round(this.split * 1000) / 1000));
  }

  /** One merge in or out of the collapsed set. */
  toggleMerge(sha: string): void {
    const merges = (this.log?.commits ?? []).filter((c) => c.parents.length > 1).map((c) => c.sha);
    this.setCollapse(toggleCollapse(this.collapse, sha, merges));
  }

  /** Which refs the graph shows. */
  get shown(): Shown {
    const { scope, refs, hide } = this.query;
    return { scope, refs, hide };
  }

  /** Shows or hides one ref (or a whole remote) in the graph. */
  showRef(ref: string, on: boolean): void {
    this.setQuery(setShown(this.shown, ref, on, this.refs ? knownRefs(this.refs) : []));
  }

  /** Whether the list is a search's answer rather than the history. */
  get searching(): boolean {
    const { q, author, path, content } = this.query;
    return !!(q || author || path || content);
  }

  setQuery(q: Partial<LogQuery>): void {
    // A new search or scope lets go of the old commit it was brought to;
    // clearing the search doesn't.
    const at = q.at ?? (q.q || q.author || q.path || q.content || q.scope || q.refs ? '' : this.query.at);
    this.query = { ...this.query, ...q, at, limit: PAGE };
    if ((q.scope || q.refs || q.hide) && this.api) savePref(shownKey(this.api.repo), JSON.stringify(this.shown));
    void this.loadLog().catch((e: unknown) => (this.loadError = failure(e).message));
  }

  say(text: string): void {
    this.notice = text;
    if (this.noticeTimer) clearTimeout(this.noticeTimer);
    this.noticeTimer = setTimeout(() => (this.notice = null), 8000);
  }

  /** Runs one write: braidd records it as an activity and answers when
   * git is done. Says what happened, then fetches everything again. */
  async write(title: string, path: string, body: object = {}, done?: string): Promise<WriteResult | null> {
    const api = this.api;
    if (!api) return null;
    return this.run(title, async (id) => {
      const r = await api.post<WriteResult>(path, body, id);
      if (!r.ok) {
        this.say(stopText(title, r.conflicts?.length ?? 0));
        this.mode = 'changes';
      } else if (done) {
        this.say(done);
      }
      return r;
    });
  }

  /** Runs something braidd does as an activity, under an ID `cancel` can
   * name; null when it failed or was cancelled. */
  run<T>(title: string, work: (activity: string) => Promise<T>): Promise<T | null> {
    return this.track(this.start(title, work));
  }

  private track<T>(going: Promise<T>): Promise<T> {
    this.going = going;
    const over = (): void => {
      if (this.going === going) this.going = null;
    };
    void going.then(over, over);
    return going;
  }

  /** Whether something the person asked for is running, or being shown. */
  get acting(): boolean {
    return this.going !== null;
  }

  /** Waits for what is running now, and for the view to show it. */
  async idle(): Promise<void> {
    while (this.going) await this.going;
  }

  /** Does something that says what git is about to do ("Push 2 commits to
   * origin/main") once the view knows where the repo stands: at once, or
   * after the first read, or after a write that is nearly done. One that
   * takes longer, like a fetch, holds nothing up. */
  when(then: () => void): void {
    const known = (): boolean => !!this.state && !!this.refs;
    if (!this.going && known()) {
      then();
      return;
    }
    const key = this.key;
    const soon = known() ? [new Promise((r) => setTimeout(r, PATIENCE))] : [];
    void Promise.race([this.idle(), ...soon]).then(() => {
      // Not in another repo, nor over a question asked meanwhile.
      if (this.key !== key || this.dialog) return;
      if (known()) then();
      else if (this.loadError) this.say(this.loadError);
    });
  }

  private async start<T>(title: string, work: (activity: string) => Promise<T>): Promise<T | null> {
    const id = newActivity();
    this.busy = title;
    this.running = id;
    this.problem = null;
    try {
      return await work(id);
    } catch (e) {
      const why = failure(e);
      if (why.cancelled) this.say(`${title}: cancelled.`);
      else this.problem = why;
      return null;
    } finally {
      // Another one may have started since.
      if (this.running === id) {
        this.busy = null;
        this.running = null;
      }
      await this.refresh();
    }
  }

  /** Stops the git command running now. Its write then answers that it was
   * cancelled, once git has cleaned up. */
  async cancel(): Promise<void> {
    if (!this.running) return;
    try {
      await cancelActivity(this.running);
    } catch {
      // It ended just before: nothing left to stop.
    }
  }

  /** Opens a dialog; one at a time. */
  ask(spec: DialogSpec): void {
    this.dialog = spec;
  }

  /** A yes-or-no question before something that loses work. */
  confirm(title: string, text: string, verb: string, run: () => Promise<unknown>, danger = true): void {
    this.ask({
      title,
      fields: [{ kind: 'note', id: 'why', text }],
      submit: () => verb,
      danger,
      run: async () => {
        await run();
      },
    });
  }

  /** Undoes the newest action, asked about first. When that one can't be,
   * shows them all: an older one is never undone in its place. */
  async undo(): Promise<void> {
    const api = this.api;
    if (!api) return;
    let list: UndoEntry[];
    try {
      list = await api.undoList();
    } catch (e) {
      this.problem = failure(e);
      return;
    }
    const last = list[0];
    if (!last) this.say('Nothing to undo.');
    else if (last.available) this.undoEntry(last);
    else this.panel = { kind: 'undo' };
  }

  /** Undoes one action, asked about first. */
  undoEntry(u: UndoEntry): void {
    this.confirm(
      'Undo',
      `Undo “${u.title}”? Branches and files go back to how they were before it.`,
      'Undo',
      () => this.write('Undo', 'undo', { id: u.id }, `Undid “${u.title}”.`),
      false,
    );
  }

  /** Compares `rev` with HEAD, or with the files on disk. */
  async compareWith(rev: string, name: string, disk = false): Promise<void> {
    const api = this.api;
    if (!api) return;
    const key = this.key;
    try {
      const c = await api.compare(rev, 'HEAD');
      if (this.key !== key) return;
      const it = { rev, name, sha: c.from };
      const head = { rev: 'HEAD', name: this.state?.head.branch ?? 'HEAD', sha: c.to };
      this.mode = 'history';
      if (disk) this.compare = { from: it, to: null, onlyFrom: 0, onlyTo: 0 };
      // Read forwards in time: from HEAD to what the other adds, unless
      // HEAD already has all of it.
      else if (c.only_from === 0) this.compare = { from: it, to: head, onlyFrom: 0, onlyTo: c.only_to };
      else this.compare = { from: head, to: it, onlyFrom: c.only_to, onlyTo: c.only_from };
    } catch (e) {
      if (this.key === key) this.problem = failure(e);
    }
  }

  /** Compares any two revisions, `from` first. */
  async compareBoth(from: string, to: string): Promise<void> {
    const api = this.api;
    if (!api) return;
    const key = this.key;
    try {
      const c = await api.compare(from, to);
      if (this.key !== key) return;
      this.mode = 'history';
      this.compare = { from: { rev: from, name: from, sha: c.from }, to: { rev: to, name: to, sha: c.to }, onlyFrom: c.only_from, onlyTo: c.only_to };
    } catch (e) {
      if (this.key === key) this.problem = failure(e);
    }
  }

  swapCompare(): void {
    const c = this.compare;
    if (c?.to) this.compare = { from: c.to, to: c.from, onlyFrom: c.onlyTo, onlyTo: c.onlyFrom };
  }

  /** The same comparison after its branches moved. Gone with them. */
  private async recompare(api: RepoApi, was: Compare): Promise<void> {
    const c = await api.compare(was.from.rev, was.to?.rev ?? 'HEAD').catch(() => null);
    if (this.compare !== was) return;
    if (!c) {
      this.compare = null;
      return;
    }
    const to = was.to && { ...was.to, sha: c.to };
    this.compare = { from: { ...was.from, sha: c.from }, to, onlyFrom: to ? c.only_from : 0, onlyTo: to ? c.only_to : 0 };
  }

  /** Shows a commit in history, selected. */
  showCommit(sha: string): void {
    this.compare = null;
    this.mode = 'history';
    this.selected = sha;
    this.picked = [sha];
    // Not in the list yet (an old commit, a hidden branch): bring it in.
    // (A list without a graph is a search's answer, and stays.)
    if (this.log?.graph && !this.log.commits.some((c) => c.sha === sha)) {
      this.setQuery({ q: '', author: '', path: '', content: '', at: sha });
    }
  }

  /** Opens a context menu at a point, or under an element. */
  openMenu(label: string, items: MenuItem[], at: { x: number; y: number } | HTMLElement): void {
    if (at instanceof HTMLElement) {
      const r = at.getBoundingClientRect();
      this.menu = { x: r.left, y: r.bottom + 2, label, items };
    } else this.menu = { x: at.x, y: at.y, label, items };
  }

  /** The commit an action applies to when none is named: the selection,
   * else HEAD. */
  get target(): string | null {
    return this.selected ?? this.state?.head.sha ?? null;
  }

  /** The number of the stash whose commit this is. */
  stashAt(sha: string | null): number | null {
    return this.refs?.stashes.find((s) => s.sha === sha)?.index ?? null;
  }

  /** A short name for a commit: its branch or tag if it has one. */
  nameOf(sha: string): string {
    const c = this.log?.commits.find((x) => x.sha === sha);
    const label = c?.refs.find((l) => l.kind === 'branch') ?? c?.refs.find((l) => l.kind === 'tag');
    return label?.name ?? short(sha);
  }

  /** The branch the repo integrates into, among the local ones: origin's,
   * else main, master, trunk or develop, else the current branch. */
  get defaultBranch(): string {
    const names = new Set(this.refs?.branches.map((b) => b.name) ?? []);
    const told = this.refs?.default_branch;
    if (told && names.has(told)) return told;
    for (const n of ['main', 'master', 'trunk', 'develop']) if (names.has(n)) return n;
    return this.state?.head.branch ?? 'main';
  }

  /** Values helper for dialogs. */
  str(v: Values, id: string): string {
    const x = v[id];
    return typeof x === 'string' ? x : '';
  }
}

export const repo = new RepoStore();
