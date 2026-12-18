// The git client's calls to braidd: reads with GET, writes with POST and a
// JSON body, every one under /v1/repos/{ws}/{repo}/ and, for a linked
// worktree, ?wt=<path>.

import { api, ApiError, currentToken } from '../api.ts';
import type {
  Activity,
  Blame,
  CommitDetail,
  Conflict,
  Diff,
  DiffQuery,
  History,
  Log,
  LogQuery,
  RebasePlan,
  Reflog,
  Refs,
  RepoState,
  Status,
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

  post<T = WriteResult>(path: string, body: object = {}): Promise<T> {
    return api<T>(this.url(path), {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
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
  log(q: LogQuery): Promise<Log> {
    return this.get('log', logParams(q));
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
  history(path: string, limit = 300): Promise<History> {
    return this.get('history', { path, limit });
  }
  reflog(ref = 'HEAD', limit = 300): Promise<Reflog> {
    return this.get('reflog', { ref, limit });
  }
  conflict(path: string): Promise<Conflict> {
    return this.get('conflict', { path });
  }
  rebasePlan(onto: string): Promise<RebasePlan> {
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

/** Clones into a folder; braidd adds the repo to the workspace. */
export function clone(body: { url: string; into: string; name?: string; ws?: string }): Promise<WriteResult> {
  return api<WriteResult>('/v1/clone', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  });
}

/** What braidd said went wrong, with git's own words when it sent them. */
export function failure(e: unknown): { message: string; output: string | null } {
  if (e instanceof ApiError) {
    const out = typeof e.body.output === 'string' && e.body.output.trim() ? e.body.output : null;
    return { message: e.message, output: out };
  }
  return { message: 'Can’t reach braidd. Is it running?', output: null };
}
