import type { Activity } from './repo/types.ts';

export type Kind = 'workspace' | 'group' | 'repo' | 'package' | 'folder' | 'file';

/** x, y, width, height in world units. */
export type Rect = [number, number, number, number];

/** One map node, as braid-stream sends it. */
export interface MapNode {
  id: string;
  kind: Kind;
  parent: string | null;
  name: string;
  path: string;
  lines: number;
  files: number;
  /** Lines changed in the last 24 hours, summed for containers. */
  changes: number;
  binary: boolean;
  /** Children on the server, loaded or not. */
  kids: number;
  rect: Rect;
  /** Lines written by agents; by agents, then changed by a person; by people
   * (on evidence). Summed for containers. The rest of `lines` is unknown. */
  ai: number;
  mixed: number;
  human: number;
}

export type SessionState = 'idle' | 'working' | 'waiting' | 'ready' | 'ended';

/** One agent session, as braid-stream sends it. */
export interface Session {
  id: string;
  /** `claude-code` or `codex`. */
  agent: string;
  /** "Claude Code", "Codex". */
  name: string;
  /** "CC", "CX". */
  monogram: string;
  model: string | null;
  state: SessionState;
  reason: 'permission' | 'input' | null;
  /** "Wants to run npm test". */
  summary: string | null;
  /** The state is Braid's guess. */
  guessed: boolean;
  seen: boolean;
  /** Waiting on the person, or finished and not seen. */
  inbox: boolean;
  repo: string | null;
  repo_name: string | null;
  branch: string | null;
  worktree: string | null;
  cwd: string;
  /** Node IDs from the workspace down to where its marker goes. */
  target: string[];
  file: string | null;
  files: string[];
  edited: number;
  added: number;
  removed: number;
  /** Unix milliseconds. */
  started: number;
  since: number;
  last: number;
  focusable: boolean;
  /** Null when Braid has read none: not the same as zero. */
  usage: Usage | null;
  /** Overlaps it's part of that call for attention. */
  overlaps: number;
}

/** Tokens the agent reported, and Braid's estimate at list price. */
export interface Usage {
  /** Tokens sent, without the cached ones. */
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
  requests: number;
  /** Millionths of a US dollar; null when no response has a known price. */
  cost: number | null;
  /** Responses left out of `cost`: their price isn't known. */
  unpriced: number;
}

/** `file`: different places, or the same change; `folder`: two sessions
 * write it in one checkout; `lines`: the same lines, and Braid couldn't try
 * the merge; `conflict`: git can't merge them. */
export type OverlapLevel = 'file' | 'folder' | 'lines' | 'conflict';

export interface OverlapSide {
  checkout: string;
  /** The worktree's folder name, or the repo's for its main checkout. */
  name: string;
  branch: string | null;
  main: boolean;
  /** Sessions that wrote one of the files here, most recent first. */
  sessions: string[];
}

export interface OverlapFile {
  path: string;
  level: OverlapLevel;
  /** Node IDs from the workspace down to the file. */
  target: string[];
  /** First and last lines where they meet, as each side has them now. */
  a: [number, number][];
  b: [number, number][];
}

/** Two checkouts, or two sessions in one, changing the same code. */
export interface Overlap {
  id: string;
  repo: string;
  repo_name: string;
  /** The worst of its files. */
  level: OverlapLevel;
  a: OverlapSide;
  b: OverlapSide;
  /** Worst first, at most 50 of `count`. */
  files: OverlapFile[];
  count: number;
  /** Unix milliseconds: at this level since. */
  since: number;
  dismissed: boolean;
}

/** What agents wrote in a node in the last 24 hours. */
export interface Heat {
  /** A file, or anything that holds one. */
  id: string;
  /** The last time, Unix milliseconds. */
  at: number;
  added: number;
  removed: number;
  sessions: number;
  /** The most recent of them, at most four. */
  by: { session: string; name: string; place: string; at: number }[];
}

/** One worktree of a workspace repo (never its main checkout). */
export interface Worktree {
  /** Braid's ID (a ULID), or the path when Braid has no record. */
  id: string;
  /** The repo node. */
  repo: string;
  repo_name: string;
  /** The folder name. */
  name: string;
  path: string;
  branch: string | null;
  base: string | null;
  /** On disk but off the map. */
  parked: boolean;
  /** The folder is gone. */
  missing: boolean;
  locked: boolean;
  /** Braid created it and its branch. */
  braid: boolean;
  setup: 'running' | 'ok' | 'failed' | null;
  setup_code: number | null;
  setup_log: string | null;
  changed: number;
  ahead: number | null;
  behind: number | null;
  /** Unix seconds; 0 when unknown. */
  created: number;
}

export type ServerMsg =
  | { t: 'snapshot'; ws: string; version: number; root: string; world: [number, number]; nodes: MapNode[] }
  | { t: 'diff'; ws: string; from: number; to: number; upserts: MapNode[]; removes: string[] }
  | { t: 'nodes'; ws: string; version: number; nodes: MapNode[] }
  | { t: 'sessions'; ws: string; sessions: Session[] }
  | { t: 'worktrees'; ws: string; worktrees: Worktree[] }
  | { t: 'overlaps'; ws: string; overlaps: Overlap[] }
  /** All of it on subscribe, then only nodes that changed. Nothing says when
   * a node goes quiet: its `at` does. */
  | { t: 'heat'; ws: string; all: boolean; nodes: Heat[] }
  /** Something in a repo changed (a write, or the index, HEAD or a ref
   * moved): views showing it fetch again. */
  | { t: 'repo'; ws: string; repo: string }
  /** A git command braidd runs for the git client started, printed or ended. */
  | { t: 'activity'; ws: string; activity: Activity }
  | { t: 'error'; message: string };

export type ClientMsg =
  | { t: 'subscribe'; ws: string; open: string[]; since: number | null }
  | { t: 'open'; ids: string[] }
  | { t: 'close'; ids: string[] };

export interface RepoInfo {
  id: string;
  name: string;
  path: string;
  branch: string | null;
  sha: string | null;
  error: string | null;
  files: number;
  changes: number;
}

export interface WorkspaceInfo {
  id: string;
  name: string;
  root: string;
  version: number;
  files: number;
  lines: number;
  changes: number;
  repos: RepoInfo[];
}

/** A folder of repos braidd found where code usually lives. */
export interface FolderSuggestion {
  path: string;
  /** `~/code`. */
  display: string;
  repos: number;
  /** A few of its repos' names. */
  sample: string[];
}

export interface FoundRepo {
  /** Relative to the folder; `.` for the folder itself. */
  path: string;
  name: string;
  group: string;
}

/** What mapping a folder would find. Looking writes nothing. */
export interface FolderPreview {
  path: string;
  display: string;
  name: string;
  /** It has a braid.toml already, whose names and groups Braid keeps. */
  has_manifest: boolean;
  /** The workspace already mapped from this folder. */
  mapped: string | null;
  /** The name of a workspace this folder overlaps. */
  overlaps: string | null;
  repos: FoundRepo[];
}

/** The git on this machine, and why Braid can't work with it. */
export interface GitCheck {
  version: string | null;
  problem: string | null;
}

export interface Hit {
  id: string;
  kind: Kind;
  name: string;
  path: string;
  lineage: string[];
}

export interface Commit {
  sha: string;
  author: string;
  time: number;
  subject: string;
}

export interface NodeDetails {
  node: MapNode;
  path: string;
  lineage: { id: string; name: string; kind: Kind }[];
  commits: Commit[];
}

export const isContainer = (k: Kind): boolean => k !== 'file';
