// App state: sign-in, the live stream, selection, lens, panels and theme.

import { api, currentToken, signIn } from './api.ts';
import { Graph } from './graph.ts';
import type { LensId } from './map/lens.ts';
import type { Mapped } from './map/mapped.ts';
import { Stream, type StreamStatus } from './stream.ts';
import { Sequence } from './repo/keys.ts';
import type { Activity } from './repo/types.ts';
import type { FolderPreview, FolderSuggestion, ServerMsg, Session, WorkspaceInfo, Worktree } from './types.ts';

export type Theme = 'system' | 'light' | 'dark';
export type AgentsTab = 'inbox' | 'fleet' | 'worktrees';
export type Phase = 'starting' | 'signin' | 'expired' | 'unreachable' | 'empty' | 'ready';
/** The map is home; the Repository view is the git client beside it. */
export type View = 'map' | 'repo';

/** A git action the Repository view offers the palette. */
export interface PaletteAction {
  id: string;
  label: string;
  detail?: string;
  hint?: string;
  run(): void;
}

export interface PaletteFind {
  actions(q: string): PaletteAction[];
  things(q: string): Promise<(PaletteAction & { kind: 'commit' | 'file' })[]>;
}

export interface MapControls {
  flyTo(id: string): void;
  /** Flies to a node only if it isn't in view. */
  reveal(id: string): void;
  fit(): void;
  zoom(factor: number): void;
}

const THEME_KEY = 'braid.theme';

function loadTheme(): Theme {
  try {
    const t = localStorage.getItem(THEME_KEY);
    return t === 'light' || t === 'dark' ? t : 'system';
  } catch {
    return 'system';
  }
}

class App {
  graph = new Graph();
  /** Bumps whenever the graph changes; read it to follow the map. */
  rev = $state(0);
  phase = $state<Phase>('starting');
  message = $state<string | null>(null);
  status = $state<StreamStatus>('connecting');
  workspaces = $state<WorkspaceInfo[]>([]);
  ws = $state<string | null>(null);
  selected = $state<string | null>(null);
  hovered = $state<string | null>(null);
  lens = $state<LensId>('changes');
  /** A commit, a branch or a comparison the Changes lens shows. */
  mapped = $state.raw<Mapped | null>(null);
  panel = $state(false);
  palette = $state(false);
  theme = $state<Theme>(loadTheme());
  /** The palette opens on workspaces, or on git actions, instead of search. */
  paletteMode = $state<'search' | 'workspaces' | 'repo'>('search');
  view = $state<View>('map');
  /** The repo the Repository view shows (a repo node ID), and the linked
   * worktree of it, by path, when not its main checkout. */
  repo = $state<string | null>(null);
  repoWt = $state<string | null>(null);
  /** Bumps for every `repo` frame: { repo, n }. */
  repoPulse = $state<{ repo: string; n: number }>({ repo: '', n: 0 });
  /** Told of every `repo` frame, whichever repo it names: frames that
   * arrive together would show `repoPulse` readers only the last. */
  readonly repoListeners = new Set<(repo: string) => void>();
  /** Git commands braidd ran in this workspace, newest first. */
  activities = $state<Activity[]>([]);
  /** Set by the Repository view while it's open. */
  repoActions = $state<PaletteAction[]>([]);
  /** What else it finds for a query: every action of every branch, tag and
   * file at once, commits and files a moment later. */
  repoFind = $state.raw<PaletteFind | null>(null);
  /** What the Repository view should show when it opens (`g c`, `g h`). */
  repoIntent = $state<'changes' | 'history' | null>(null);
  /** Agent sessions in this workspace, as the daemon last sent them. */
  sessions = $state<Session[]>([]);
  /** Worktrees of this workspace's repos, as the daemon last sent them. */
  worktrees = $state<Worktree[]>([]);
  /** The floating agents panel (inbox, fleet and worktrees). */
  agents = $state(false);
  agentsTab = $state<AgentsTab>('inbox');
  /** Set to open the worktrees tab with its "New worktree" form showing. */
  worktreeForm = $state(false);
  /** The session last picked from a marker or a card. */
  session = $state<string | null>(null);
  /** The "Add a workspace" dialog, over the map. */
  adding = $state(false);
  /** A passing word after an action that has no place of its own. */
  notice = $state<string | null>(null);
  private noticeTimer: ReturnType<typeof setTimeout> | null = null;

  controls: MapControls | null = null;
  /** `g r`, `g m`, `g c`, `g h`: one tracker the shell and the Repository
   * view share, so a sequence's second key never also fires the view's own
   * single-key action (`g m` is not "merge"). */
  readonly keys = new Sequence(['g']);
  private stream: Stream | null = null;
  private pendingFly: string | null = null;

  async start(): Promise<void> {
    let token: string | null;
    let linkWs: string | null;
    try {
      const s = await signIn();
      token = s.token;
      linkWs = s.ws;
      if (!token) {
        this.phase = s.error ? 'expired' : 'signin';
        this.message = s.error;
        return;
      }
    } catch {
      this.phase = 'unreachable';
      return;
    }
    try {
      this.workspaces = await api<WorkspaceInfo[]>('/v1/workspaces');
    } catch (e) {
      const status = (e as { status?: number }).status;
      this.phase = status === 401 ? 'signin' : 'unreachable';
      return;
    }
    const first = this.workspaces.find((w) => w.id === linkWs) ?? this.workspaces[0];
    if (!first) {
      this.phase = 'empty';
      return;
    }
    this.open(first.id);
  }

  get workspace(): WorkspaceInfo | undefined {
    return this.workspaces.find((w) => w.id === this.ws);
  }

  open(id: string): void {
    const token = currentToken();
    if (!token) return;
    this.stream?.stop();
    this.graph = new Graph();
    this.selected = null;
    this.hovered = null;
    this.panel = false;
    this.sessions = [];
    this.worktrees = [];
    this.activities = [];
    this.session = null;
    this.mapped = null;
    if (this.ws !== id) {
      this.repo = null;
      this.repoWt = null;
    }
    this.ws = id;
    this.phase = 'ready';
    this.rev++;
    history.replaceState(null, '', `${location.pathname}${location.search}#ws=${id}`);
    const stream = new Stream(token, id, {
      message: (m) => this.onMessage(m),
      status: (s) => (this.status = s),
      subscription: () => ({ open: [...this.graph.opened], since: this.graph.version }),
    });
    this.stream = stream;
    stream.start();
  }

  private onMessage(msg: ServerMsg): void {
    if (msg.t === 'error') {
      this.message = msg.message;
      return;
    }
    if (msg.t === 'sessions') {
      if (msg.ws === this.ws) this.sessions = msg.sessions;
      return;
    }
    if (msg.t === 'worktrees') {
      if (msg.ws === this.ws) this.worktrees = msg.worktrees;
      return;
    }
    if (msg.t === 'repo') {
      if (msg.ws !== this.ws) return;
      this.repoPulse = { repo: msg.repo, n: this.repoPulse.n + 1 };
      for (const f of this.repoListeners) f(msg.repo);
      return;
    }
    if (msg.t === 'activity') {
      if (msg.ws === this.ws) this.noteActivity(msg.activity);
      return;
    }
    if (this.graph.apply(msg) === 'gap') {
      this.stream?.resync();
      return;
    }
    if (this.selected && !this.graph.nodes.has(this.selected)) this.selected = null;
    if (this.hovered && !this.graph.nodes.has(this.hovered)) this.hovered = null;
    this.rev++;
    const target = this.pendingFly;
    if (target && this.graph.nodes.has(target)) {
      this.pendingFly = null;
      this.select(target);
      this.controls?.flyTo(target);
    }
  }

  /** Adds or updates an activity, newest first; keeps the last 200. */
  noteActivity(a: Activity): void {
    const rest = this.activities.filter((x) => x.id !== a.id);
    this.activities = [a, ...rest].sort((x, y) => y.started - x.started).slice(0, 200);
  }

  /** Opens the Repository view, on a repo when given; else on the repo
   * picked on the map, the one shown last, or the first. */
  openRepo(repo?: string | null, wt: string | null = null): void {
    const repos = (this.workspace?.repos ?? []).filter((r) => !r.error);
    const picked = this.selected ? this.graph.lineage(this.selected).find((n) => n.kind === 'repo')?.id : undefined;
    const want = repo ?? (picked && repos.some((r) => r.id === picked) ? picked : null) ?? this.repo ?? repos[0]?.id ?? null;
    if (want !== this.repo || repo !== undefined) this.repoWt = wt;
    this.repo = want;
    this.view = 'repo';
    this.panel = false;
  }

  /** Back to the map. */
  openMap(): void {
    this.view = 'map';
  }

  /** What the Changes lens shows now, while it is the lens. */
  get shownChange(): Mapped | null {
    return this.lens === 'changes' ? this.mapped : null;
  }

  /** Shows it on the map, in the Changes lens. */
  showChange(m: Mapped): void {
    this.mapped = m;
    this.lens = 'changes';
    this.openMap();
    this.controls?.reveal(m.request.repo);
  }

  /** Asks for the children of containers not loaded yet. */
  openContainers(ids: string[]): void {
    const fresh = ids.filter((id) => !this.graph.opened.has(id));
    if (!fresh.length) return;
    for (const id of fresh) this.graph.opened.add(id);
    this.stream?.send({ t: 'open', ids: fresh });
  }

  select(id: string | null): void {
    this.selected = id;
  }

  /** Flies to a node, loading its ancestors first when needed. */
  flyTo(id: string, lineage: string[] = []): void {
    if (this.graph.nodes.has(id)) {
      this.select(id);
      this.controls?.flyTo(id);
      return;
    }
    this.pendingFly = id;
    this.openContainers(lineage.filter((l) => l !== id));
  }

  setTheme(t: Theme): void {
    this.theme = t;
    try {
      if (t === 'system') localStorage.removeItem(THEME_KEY);
      else localStorage.setItem(THEME_KEY, t);
    } catch {
      // Not persisted; still applied.
    }
  }

  /** Picks a session: shows where it works on the map. */
  showSession(s: Session): void {
    this.session = s.id;
    const target = s.target[s.target.length - 1];
    if (target) this.flyTo(target, s.target);
  }

  /** Opens the agents panel on a tab. */
  openAgents(tab: AgentsTab = this.agentsTab): void {
    this.agentsTab = tab;
    this.agents = true;
  }

  /** Takes a finished turn out of the inbox. It tells the agent nothing. */
  async seen(id: string): Promise<void> {
    await api(`/v1/sessions/${encodeURIComponent(id)}/seen`, { method: 'POST' });
    // braidd's next sessions frame says the same; don't wait for it.
    this.sessions = this.sessions.map((s) => (s.id === id ? { ...s, seen: true, inbox: s.state === 'waiting' } : s));
  }

  /** Brings the session's terminal forward. Answering happens there. */
  async jump(id: string): Promise<{ focused: boolean; message: string; cwd: string }> {
    return api(`/v1/sessions/${encodeURIComponent(id)}/focus`, { method: 'POST' });
  }

  /** Folders of repos where code usually lives on this machine. */
  suggestFolders(): Promise<FolderSuggestion[]> {
    return api<FolderSuggestion[]>('/v1/folders/suggest');
  }

  /** What mapping a folder would find; braidd writes nothing. */
  previewFolder(path: string): Promise<FolderPreview> {
    return api<FolderPreview>('/v1/folders/preview', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ path }),
    });
  }

  /** Maps a folder (what `braid init` does), then opens it. */
  async addWorkspace(path: string): Promise<void> {
    const r = await api<{ id: string }>('/v1/workspaces', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ path }),
    });
    this.workspaces = await api<WorkspaceInfo[]>('/v1/workspaces');
    this.adding = false;
    this.open(r.id);
  }

  /** Stops mapping this workspace. Its folder and braid.toml stay. */
  async forgetWorkspace(): Promise<void> {
    const gone = this.workspace;
    if (!gone) return;
    await api('/v1/workspaces/forget', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ ws: gone.id }),
    });
    this.workspaces = await api<WorkspaceInfo[]>('/v1/workspaces');
    this.say(`Braid stopped mapping ${gone.name}. Its folder and braid.toml are as they were: add the folder again to bring it back.`);
    const next = this.workspaces[0];
    if (next) {
      this.open(next.id);
      return;
    }
    this.stream?.stop();
    this.stream = null;
    this.graph = new Graph();
    this.ws = null;
    this.sessions = [];
    this.worktrees = [];
    this.agents = false;
    this.panel = false;
    this.phase = 'empty';
    this.rev++;
    history.replaceState(null, '', `${location.pathname}${location.search}`);
  }

  /** Shows a short notice for a few seconds. */
  say(text: string): void {
    this.notice = text;
    if (this.noticeTimer) clearTimeout(this.noticeTimer);
    this.noticeTimer = setTimeout(() => (this.notice = null), 10_000);
  }

  /** Opens the worktrees tab at its "New worktree" form. */
  newWorktree(): void {
    this.worktreeForm = true;
    this.openAgents('worktrees');
  }

  /** Reads every worktree now, not from braidd's last read. */
  async loadWorktrees(): Promise<void> {
    const ws = this.ws;
    if (!ws) return;
    const list = await api<Worktree[]>(`/v1/worktrees?ws=${encodeURIComponent(ws)}&fresh=true`);
    if (this.ws === ws) this.worktrees = list;
  }

  /** Gives a task its own worktree and branch; braidd runs the repo's setup. */
  async createWorktree(repo: string, name: string, from: string): Promise<Worktree> {
    const wt = await api<Worktree>('/v1/worktrees', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ ws: this.ws, repo, name, from: from.trim() || null }),
    });
    // The next worktrees frame says the same; show it now.
    if (!this.worktrees.some((w) => w.path === wt.path)) this.worktrees = [...this.worktrees, wt];
    return wt;
  }

  async parkWorktree(w: Worktree, parked: boolean): Promise<void> {
    await this.worktreeCall('park', { path: w.path, parked });
    this.worktrees = this.worktrees.map((x) => (x.path === w.path ? { ...x, parked } : x));
  }

  async setupWorktree(w: Worktree): Promise<void> {
    await this.worktreeCall('setup', { path: w.path });
    this.worktrees = this.worktrees.map((x) => (x.path === w.path ? { ...x, setup: 'running' } : x));
  }

  /** Removes it and the branch Braid made for it. Without `force`, braidd
   * refuses (409) while anything would be lost. */
  async removeWorktree(w: Worktree, force: boolean): Promise<{ deleted_branch: string | null; kept_branch: string | null }> {
    const r = await this.worktreeCall<{ deleted_branch: string | null; kept_branch: string | null }>('remove', {
      path: w.path,
      force,
    });
    this.worktrees = this.worktrees.filter((x) => x.path !== w.path);
    return r;
  }

  private worktreeCall<T = unknown>(action: string, body: object): Promise<T> {
    return api<T>(`/v1/worktrees/${action}`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ ws: this.ws, ...body }),
    });
  }

  async tidy(): Promise<void> {
    if (this.ws) await api(`/v1/tidy/${this.ws}`, { method: 'POST' });
  }
}

export const app = new App();
