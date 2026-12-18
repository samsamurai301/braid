// The git client's wire types: exactly what braidd serialises under
// /v1/repos/{ws}/{repo}/… (docs/plan/06-git-client.md, appendix).

export interface RepoState {
  /** The worktree folder shown. */
  root: string;
  head: { branch: string | null; sha: string | null; detached: boolean; unborn: boolean };
  upstream: { name: string; ahead: number; behind: number; gone: boolean } | null;
  op: RepoOp | null;
  counts: { staged: number; unstaged: number; untracked: number; conflicted: number };
  stashes: number;
}

export type OpKind = 'merge' | 'rebase' | 'cherry-pick' | 'revert' | 'bisect';

export interface RepoOp {
  kind: OpKind;
  /** Rebase: the current step and the number of steps. */
  step: number | null;
  total: number | null;
  /** Rebase: the branch being rebased. */
  head_name: string | null;
  /** Rebase: the onto SHA; merge, cherry-pick, revert: the incoming SHA. */
  onto: string | null;
  /** A person's name for the incoming side (a branch name when known). */
  label: string | null;
  /** MERGE_MSG: the prepared commit message. */
  message: string | null;
}

export type Code = '.' | 'M' | 'A' | 'D' | 'R' | 'C' | 'T' | 'U' | '?';

export interface FileStatus {
  path: string;
  /** Rename or copy source. */
  orig: string | null;
  /** Staged side; '?' for untracked. */
  index: Code;
  /** Working-tree side; '?' for untracked. */
  work: Code;
  /** 'UU' | 'AA' | 'DD' | 'AU' | 'UA' | 'DU' | 'UD'. */
  conflict: string | null;
  submodule: boolean;
}

export interface Status {
  files: FileStatus[];
}

export interface Branch {
  name: string;
  sha: string;
  current: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  gone: boolean;
  /** Checked out in another worktree at this path. */
  worktree: string | null;
  /** The tip commit. */
  subject: string;
  time: number;
}

export interface RemoteBranch {
  remote: string;
  name: string;
  /** `origin/x`. */
  full: string;
  sha: string;
  time: number;
}

export interface Remote {
  name: string;
  fetch_url: string;
  push_url: string;
  branches: RemoteBranch[];
}

export interface Tag {
  name: string;
  sha: string;
  annotated: boolean;
  message: string | null;
  time: number;
}

export interface Stash {
  index: number;
  sha: string;
  message: string;
  time: number;
}

export interface WorktreeRef {
  path: string;
  branch: string | null;
  sha: string | null;
  main: boolean;
  current: boolean;
  locked: boolean;
  prunable: boolean;
}

export interface Submodule {
  path: string;
  sha: string | null;
  state: 'ok' | 'modified' | 'uninitialized' | 'conflict';
}

export interface Refs {
  head: string | null;
  branches: Branch[];
  remotes: Remote[];
  tags: Tag[];
  stashes: Stash[];
  worktrees: WorktreeRef[];
  submodules: Submodule[];
}

export interface RefLabel {
  kind: 'head' | 'branch' | 'remote' | 'tag' | 'stash';
  name: string;
  current: boolean;
}

export interface LogCommit {
  sha: string;
  parents: string[];
  author: string;
  email: string;
  time: number;
  subject: string;
  refs: RefLabel[];
  /** Has a note in refs/notes/ai. */
  ai: boolean;
}

/** [kind, from_lane, to_lane, colour]: kind 0 through (top to bottom),
 * 1 into the node (top of from_lane to the node), 2 out of the node (node
 * to the bottom of to_lane). */
export type Line = [0 | 1 | 2, number, number, number];

export interface GraphRow {
  lane: number;
  color: number;
  lines: Line[];
}

export interface Log {
  commits: LogCommit[];
  graph: GraphRow[] | null;
  width: number;
  more: boolean;
}

export type ChangeStatus = 'A' | 'M' | 'D' | 'R' | 'C' | 'T';

export interface ChangedFile {
  path: string;
  orig: string | null;
  status: ChangeStatus;
  added: number | null;
  removed: number | null;
  binary: boolean;
}

export interface Signature {
  status: 'good' | 'bad' | 'unknown' | 'expired' | 'revoked' | 'error' | 'none';
  signer: string | null;
  key: string | null;
}

export interface AiSummary {
  ai_lines: number;
  agents: string[];
  sessions: number;
}

export interface CommitDetail {
  sha: string;
  parents: string[];
  children: string[];
  author: string;
  email: string;
  time: number;
  committer: string;
  committer_email: string;
  commit_time: number;
  subject: string;
  body: string;
  refs: RefLabel[];
  files: ChangedFile[];
  signature: Signature;
  ai: AiSummary | null;
}

export interface DiffLine {
  k: ' ' | '+' | '-' | '\\';
  o: number | null;
  n: number | null;
  t: string;
}

export interface Hunk {
  header: string;
  old_start: number;
  old_lines: number;
  new_start: number;
  new_lines: number;
  lines: DiffLine[];
}

export interface DiffFile {
  path: string;
  orig: string | null;
  status: ChangeStatus;
  binary: boolean;
  image: boolean;
  old_mode: string | null;
  new_mode: string | null;
  hunks: Hunk[];
  /** Over 5,000 lines: ask again with full=1. */
  truncated: boolean;
  /** Hash of this file's diff text, for `lines`. */
  key: string;
}

export interface Diff {
  files: DiffFile[];
}

export type DiffFrom = 'work' | 'index' | 'commit' | 'range' | 'stash';
export type Whitespace = 'none' | 'all' | 'change' | 'eol';

export interface DiffQuery {
  from: DiffFrom;
  path?: string;
  sha?: string;
  base?: string;
  index?: number;
  parent?: number;
  ws?: Whitespace;
  context?: number;
  full?: boolean;
}

export type AuthorKind = 'human' | 'ai' | 'mixed' | 'unknown';
export type Grade = 'A' | 'B' | 'C' | 'D' | 'U';

export interface BlameLine {
  line: number;
  text: string;
  /** Null for lines not committed yet. */
  sha: string | null;
  author: string | null;
  time: number | null;
  summary: string | null;
  kind: AuthorKind;
  grade: Grade;
  /** Tool name, e.g. "Claude Code". */
  agent: string | null;
}

export interface Blame {
  path: string;
  lines: BlameLine[];
}

export interface History {
  commits: (LogCommit & { path: string })[];
}

export interface ReflogEntry {
  selector: string;
  sha: string;
  old: string | null;
  action: string;
  message: string;
  time: number;
}

export interface Reflog {
  entries: ReflogEntry[];
}

export interface Conflict {
  path: string;
  /** 'UU', 'AA', 'DU', … */
  kind: string;
  base: string | null;
  ours: string | null;
  theirs: string | null;
  /** The file on disk, with markers. */
  merged: string | null;
  ours_label: string;
  theirs_label: string;
  binary: boolean;
}

/** Oldest first. */
export interface RebasePlan {
  onto: string;
  commits: LogCommit[];
}

export type StepAction = 'pick' | 'reword' | 'edit' | 'squash' | 'fixup' | 'drop';

export interface Step {
  sha: string;
  action: StepAction;
  message?: string;
}

export interface WriteResult {
  /** False when it stopped on conflicts. */
  ok: boolean;
  activity: string;
  /** The new HEAD or commit, when there is one. */
  sha?: string;
  /** Paths, when it stopped on conflicts. */
  conflicts?: string[];
  /** An undo entry, when it can be undone. */
  undo?: string;
}

export interface Activity {
  id: string;
  ws: string;
  repo: string;
  title: string;
  /** The git command line. */
  command: string;
  state: 'running' | 'ok' | 'failed' | 'cancelled';
  /** Unix milliseconds. */
  started: number;
  ended: number | null;
  /** 0..1, from git's progress lines. */
  progress: number | null;
  /** The last 16 KB. */
  output: string;
}

export interface UndoEntry {
  id: string;
  title: string;
  time: number;
  available: boolean;
}

/** What `log` is asked for. */
export interface LogQuery {
  limit: number;
  order: 'topo' | 'date';
  scope: 'all' | 'head' | 'refs';
  refs: string[];
  first_parent: boolean;
  reflog: boolean;
  q: string;
  author: string;
  path: string;
  content: string;
}

/** A changed file as file lists show it, whatever it came from. */
export interface FileItem {
  path: string;
  orig: string | null;
  status: ChangeStatus | Code;
  added: number | null;
  removed: number | null;
  binary: boolean;
}
