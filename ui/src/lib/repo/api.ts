// The git client's calls to braidd: reads with GET, writes with POST and a
// JSON body, every one under /v1/repos/{ws}/{repo}/ and, for a linked
// worktree, ?wt=<path>.

import { api, ApiError, currentToken } from '../api.ts';
import type { LineSpot } from './lines.ts';
import type {
  Activity,
  AgentId,
  AiAgent,
  Blame,
  Commands,
  CommitDetail,
  Conflict,
  Diff,
  DiffQuery,
  FetchedAll,
  Flow,
  Forge,
  GitSettings,
  History,
  IgnoreTemplate,
  Lfs,
  LfsLock,
  Log,
  LogQuery,
  PredictAsk,
  Prediction,
  Problem,
  PullRequest,
  RebasePlan,
  Reflog,
  Refs,
  RepoState,
  Stale,
  Stats,
  Status,
  TagInfo,
  UndoEntry,
  WriteResult,
} from './types.ts';

type Param = string | number | boolean | null | undefined;

/** `?a=1&b=x`, leaving out empty, false and missing values. */
export function query(params: Record<string, Param>): string {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v === null || v === undefined || v === '' || v === false) continue;
    q.set(k, v === true ? '1' : String(v));
  }
  const s = q.toString();
  return s ? `?${s}` : '';
}

/** The log query as braidd reads it. */
export function logParams(q: LogQuery): Record<string, Param> {
  return {
    limit: q.limit,
    order: q.order,
    scope: q.scope,
    refs: q.scope === 'refs' ? q.refs.join(',') : null,
    first_parent: q.first_parent,
    reflog: q.reflog,
    q: q.q.trim(),
    author: q.author.trim(),
    path: q.path.trim(),
    content: q.content.trim(),
  };
}

export function diffParams(q: DiffQuery): Record<string, Param> {
  return {
    from: q.from,
    path: q.path,
    sha: q.sha,
    base: q.base,
    index: q.index,
    parent: q.parent,
    ws: q.ws && q.ws !== 'none' ? q.ws : null,
    context: q.context,
    full: q.full,
  };
}

const as = (activity?: string): Record<string, string> => (activity ? { 'x-braid-activity': activity } : {});

/** An ID for a write's activity, picked here. */
export const newActivity = (): string => crypto.randomUUID();

export class RepoApi {
  constructor(
    readonly ws: string,
    readonly repo: string,
    readonly wt: string | null = null,
  ) {}

  private url(path: string, params: Record<string, Param> = {}): string {
    const base = `/v1/repos/${encodeURIComponent(this.ws)}/${encodeURIComponent(this.repo)}/${path}`;
    return base + query({ ...params, wt: this.wt });
  }

  get<T>(path: string, params: Record<string, Param> = {}): Promise<T> {
    return api<T>(this.url(path, params));
  }

  /** Posts a write. With `activity`, braidd runs it under that ID, so it
   * can be cancelled while it runs. */
  post<T = WriteResult>(path: string, body: object = {}, activity?: string): Promise<T> {
    return api<T>(this.url(path), {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...as(activity) },
      body: JSON.stringify(body),
    });
  }

  state(): Promise<RepoState> {
    return this.get('state');
  }
  status(): Promise<Status> {
    return this.get('status');
  }
  refs(): Promise<Refs> {
    return this.get('refs');
  }
  /** The log; `collapse` is `all` or merge SHAs whose side is hidden. */
  log(q: LogQuery, collapse: string | null = null): Promise<Log> {
    return this.get('log', { ...logParams(q), collapse });
  }
  ignoreTemplates(): Promise<{ templates: IgnoreTemplate[] }> {
    return this.get('ignore/templates');
  }
  /** A file on disk (WORK), in the index (INDEX) or at a revision, as
   * text; empty when it doesn't exist there. */
  async text(rev: string, path: string): Promise<string> {
    const res = await fetch(this.url('blob', { rev, path }), {
      headers: { authorization: `Bearer ${currentToken() ?? ''}` },
    });
    if (res.status === 404) return '';
    if (!res.ok) throw new ApiError(res.status, `Braid couldn’t read ${path}.`);
    return res.text();
  }
  commit(sha: string): Promise<CommitDetail> {
    return this.get(`commit/${encodeURIComponent(sha)}`);
  }
  diff(q: DiffQuery): Promise<Diff> {
    return this.get('diff', diffParams(q));
  }
  blame(path: string, rev?: string | null): Promise<Blame> {
    return this.get('blame', { path, rev });
  }
  /** A file's history, or with `lines` the commits that changed those
   * lines of it, as counted in `lines.rev`. */
  history(path: string, limit = 300, lines: LineSpot | null = null): Promise<History> {
    return this.get('history', { path, limit, lines: lines ? `${lines.from},${lines.to}` : null, rev: lines?.rev });
  }
  lfs(): Promise<Lfs> {
    return this.get('lfs');
  }
  /** Asks the LFS server: a network call, so only on request. */
  lfsLocks(): Promise<{ locks: LfsLock[] }> {
    return this.get('lfs/locks');
  }
  flow(): Promise<Flow> {
    return this.get('flow');
  }
  commands(): Promise<Commands> {
    return this.get('commands');
  }
  stats(days: number | null): Promise<Stats> {
    return this.get('stats', { days });
  }
  forge(): Promise<Forge> {
    return this.get('forge');
  }
  tag(name: string): Promise<TagInfo> {
    return this.get('tag', { name });
  }
  stale(into: string): Promise<Stale> {
    return this.get('branches/stale', { into });
  }
  predict(ask: PredictAsk): Promise<Prediction> {
    return this.get('predict', { op: ask.op, rev: ask.rev, revs: ask.revs?.join(','), mainline: ask.mainline });
  }
  prs(state: 'open' | 'closed' | 'merged' | 'all'): Promise<{ prs: PullRequest[] }> {
    return this.get('prs', { state });
  }
  /** Writes a commit message through the person's agent; never commits. */
  aiMessage(agent: AgentId, amend: boolean): Promise<{ message: string; activity: string }> {
    return this.post('ai/message', { agent, amend });
  }
  /** Reviews `branch` (null: the one checked out) against where it left
   * `base` (null: the default branch). */
  aiReview(agent: AgentId, base: string | null, branch: string | null): Promise<{ review: string; activity: string }> {
    return this.post('ai/review', { agent, base, branch });
  }
  /** Opens the repo, a folder or a file in the editor, a terminal or the
   * file manager on this machine. */
  open(what: 'files' | 'terminal' | 'editor', path: string | null = null, line: number | null = null): Promise<{ ok: boolean; message: string }> {
    return this.post('open', { what, path, line });
  }
  reflog(ref = 'HEAD', limit = 300): Promise<Reflog> {
    return this.get('reflog', { ref, limit });
  }
  conflict(path: string): Promise<Conflict> {
    return this.get('conflict', { path });
  }
  /** The commits a rebase onto `onto` replays, or every one with null. */
  rebasePlan(onto: string | null): Promise<RebasePlan> {
    return this.get('rebase/plan', { onto });
  }
  undoList(): Promise<UndoEntry[]> {
    return this.get('undo');
  }

  /** A patch as text: a commit, a range or the working tree. */
  async patch(params: Record<string, Param>): Promise<string> {
    const res = await fetch(this.url('patch', params), { headers: { authorization: `Bearer ${currentToken() ?? ''}` } });
    if (!res.ok) throw new ApiError(res.status, `Braid couldn’t make the patch (${res.status}).`);
    return res.text();
  }

  /** A file's bytes at a revision, in the index (`INDEX`) or on disk
   * (`WORK`), as an object URL for an <img>. The caller revokes it. */
  async blob(rev: string, path: string): Promise<string> {
    const res = await fetch(this.url('blob', { rev, path }), {
      headers: { authorization: `Bearer ${currentToken() ?? ''}` },
    });
    if (!res.ok) throw new ApiError(res.status, `Braid couldn’t read ${path} at ${rev}.`);
    return URL.createObjectURL(await res.blob());
  }
}

/** Every activity of a workspace, newest first. */
export function activities(ws: string): Promise<Activity[]> {
  return api<Activity[]>(`/v1/activity${query({ ws })}`);
}

export function cancelActivity(id: string): Promise<unknown> {
  return api(`/v1/activity/${encodeURIComponent(id)}/cancel`, { method: 'POST' });
}

/** The agent CLIs braidd can run on this machine. */
export function aiAgents(): Promise<{ agents: AiAgent[] }> {
  return api<{ agents: AiAgent[] }>('/v1/ai/agents');
}

/** Makes a new repo in a folder; braidd adds it to the workspace when it
 * sits inside it. */
export function initRepo(body: { path: string; ws?: string }): Promise<{ ok: boolean; path: string; added: boolean }> {
  return api('/v1/init', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
}

/** Clones into a folder; braidd adds the repo to the workspace. */
export function clone(body: { url: string; into: string; name?: string; ws?: string }, activity?: string): Promise<WriteResult> {
  return api<WriteResult>('/v1/clone', {
    method: 'POST',
    headers: { 'content-type': 'application/json', ...as(activity) },
    body: JSON.stringify(body),
  });
}

/** Fetches every repo of a workspace, a few at a time. */
export function fetchAll(ws: string, prune: boolean, activity?: string): Promise<FetchedAll> {
  return api<FetchedAll>('/v1/fetch', {
    method: 'POST',
    headers: { 'content-type': 'application/json', ...as(activity) },
    body: JSON.stringify({ ws, prune }),
  });
}

export function gitSettings(): Promise<GitSettings> {
  return api<GitSettings>('/v1/settings/git');
}

export function setGitSettings(to: GitSettings): Promise<GitSettings> {
  return api<GitSettings>('/v1/settings/git', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(to),
  });
}

/** What braidd said went wrong, with git's own words when it sent them. */
export function failure(e: unknown): Problem {
  if (e instanceof ApiError) {
    const out = typeof e.body.output === 'string' && e.body.output.trim() ? e.body.output : null;
    const unmerged = Array.isArray(e.body.unmerged) ? (e.body.unmerged as Problem['unmerged']) : undefined;
    const inTheWay = Array.isArray(e.body.in_the_way) ? (e.body.in_the_way as string[]) : undefined;
    return { message: e.message, output: out, ...(unmerged ? { unmerged } : {}), ...(inTheWay ? { in_the_way: inTheWay } : {}), ...(e.body.cancelled === true ? { cancelled: true } : {}) };
  }
  return { message: 'Can’t reach braidd. Is it running?', output: null };
}
