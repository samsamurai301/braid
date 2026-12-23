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

/** One repo of the workspace at a glance, read from git (GET
 * /v1/repos/{ws}). */
export interface RepoBrief {
  id: string;
  name: string;
  branch: string | null;
  sha: string | null;
  /** Paths with uncommitted changes. */
  changed: number;
  conflicted: number;
  ahead: number;
  behind: number;
  error: string | null;
}

export type OpKind = 'merge' | 'rebase' | 'cherry-pick' | 'revert' | 'bisect';

export interface RepoOp {
  kind: OpKind;
  /** Rebase: the current step and the number of steps. Bisect: how many
   * commits are left when it can't tell them apart. */
  step: number | null;
  total: number | null;
  /** Rebase: the branch being rebased. */
  head_name: string | null;
  /** Rebase: the onto SHA; merge, cherry-pick, revert: the incoming SHA;
   * bisect: the commit it found. */
  onto: string | null;
  /** A person's name for the incoming side (a branch name when known). */
  label: string | null;
  /** MERGE_MSG: the prepared commit message; bisect: what it found, by its
   * subject. */
  message: string | null;
  /** Bisect: the mark it still needs, for another commit than HEAD. */
  waits_for?: 'good' | 'bad' | null;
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

/** One tag in full (`GET tag`). */
export interface TagInfo {
  name: string;
  /** What it points at, peeled, and that commit's subject. */
  sha: string;
  kind: 'commit' | 'tree' | 'blob';
  subject: string | null;
  /** The tag's own object; null for a lightweight tag, as is the rest. */
  object: string | null;
  tagger: string | null;
  email: string | null;
  time: number | null;
  message: string | null;
  signature: Signature;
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

/** A submodule with commits of its own that are on no remote of it. */
export interface NotPushed {
  path: string;
  commits: number;
}

export interface Refs {
  head: string | null;
  /** The branch the others integrate into: origin's, else main, master… */
  default_branch: string | null;
  branches: Branch[];
  remotes: Remote[];
  tags: Tag[];
  stashes: Stash[];
  worktrees: WorktreeRef[];
  submodules: Submodule[];
}

export interface RefLabel {
  /** `bisect-…`: a mark, named by its word (good, bad, skipped or the person's own). */
  kind: 'head' | 'branch' | 'remote' | 'tag' | 'stash' | 'bisect-good' | 'bisect-bad' | 'bisect-skip';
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
  /** Commits hidden behind this merge while it's collapsed; 0 (or absent,
   * from an older braidd) when none. */
  collapsed?: number;
}

/** An ignore-file template braidd offers. */
export interface IgnoreTemplate {
  id: string;
  name: string;
  lines: string[];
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
  /** Newer commits left out above the first one listed. */
  skip: number;
  /** The commit a SHA in the search, or `at`, named: it is in the list. */
  found: string | null;
  /** Listed commits HEAD has and its upstream doesn't, and the other way
   * round. */
  push: string[];
  pull: string[];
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

/** Who wrote the lines a commit adds, as the note sealed with it says. */
export interface CommitAuthorship {
  ai: number;
  mixed: number;
  human: number;
  /** No evidence either way; never counted as human. */
  unknown: number;
  /** Named by the note, most lines first. */
  agents: string[];
  people: string[];
  sessions: number;
  /** The weakest evidence behind a claim here; null without a claim. */
  grade: Grade | null;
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
  /** Null when it adds no lines, and for a merge whose own note says nothing. */
  authorship: CommitAuthorship | null;
  /** The sessions whose lines it holds, from the same note. */
  sessions?: CommitSession[];
}

export interface CommitSession {
  key: string;
  /** Braid's ID, while Braid still has the session to show. */
  id: string | null;
  name: string;
  model: string | null;
  lines: number;
  /** Lines a person changed before committing. */
  mixed: number;
  grade: string;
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

export interface SubmoduleCommit {
  sha: string;
  subject: string;
  author: string;
  time: number;
}

/** A submodule's move from one commit to another. */
export interface SubmoduleMove {
  old: string | null;
  new: string | null;
  /** Commits the move brings in and leaves behind, newest first. */
  added: SubmoduleCommit[];
  removed: SubmoduleCommit[];
  /** A list was cut to 100. */
  more: boolean;
  /** This clone hasn't both commits, so the lists are empty. */
  missing: boolean;
  /** It has changes of its own that aren't committed. */
  dirty: boolean;
}

export interface DiffFile {
  path: string;
  orig: string | null;
  status: ChangeStatus;
  binary: boolean;
  image: boolean;
  old_mode: string | null;
  new_mode: string | null;
  /** Bytes before and after, for binary files; null where there's no file. */
  old_size: number | null;
  new_size: number | null;
  submodule: SubmoduleMove | null;
  hunks: Hunk[];
  /** Over 5,000 lines: ask again with full=1. */
  truncated: boolean;
  /** Lines added and removed in all of it, when only the start is here. */
  whole?: [number, number] | null;
  /** Hash of this file's diff text, for `lines`. */
  key: string;
}

export interface Diff {
  files: DiffFile[];
}

/** `tree` is `base` against the files on disk; `stash-work` is the files a
 * stash changed, as it has them, against what's on disk. */
export type DiffFrom = 'work' | 'index' | 'commit' | 'range' | 'tree' | 'stash' | 'stash-work';
export type Whitespace = 'none' | 'all' | 'change' | 'eol';

export interface DiffQuery {
  from: DiffFrom;
  path?: string;
  /** Where a renamed file was before. */
  orig?: string | null;
  sha?: string;
  base?: string;
  index?: number;
  parent?: number;
  ws?: Whitespace;
  context?: number;
  full?: boolean;
}

/** Two revisions, and the commits each has that the other doesn't. */
export interface Comparison {
  from: string;
  to: string;
  only_from: number;
  only_to: number;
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
  /** The same conflicts with the lines from before both sides in each; one
   * here can cover several in `merged`. Null when a side has no text. */
  diff3: string | null;
  ours_label: string;
  theirs_label: string;
  /** Not text to merge by line (binary, or not UTF-8): the texts above are
   * null, and one side is kept whole. */
  binary: boolean;
  /** Whether each side has the file; the other one deleted it. */
  has_ours: boolean;
  has_theirs: boolean;
}

/** Oldest first. */
export interface RebasePlan {
  onto: string;
  commits: LogCommit[];
  /** Replaying them just as they are would still change the branch: the
   * base moved, or there are merges to leave out. */
  moves: boolean;
}

export type StepAction = 'pick' | 'reword' | 'edit' | 'squash' | 'fixup' | 'drop';

export interface Step {
  sha: string;
  action: StepAction;
  message?: string;
}

/** What fetching every repo of a workspace did, by repo name. */
export interface FetchedAll {
  /** False when some repo's fetch failed. */
  ok: boolean;
  activity: string;
  fetched: string[];
  failed: { repo: string; error: string }[];
  without_remotes: string[];
}

export interface GitSettings {
  /** Minutes between background fetches; null is never. */
  fetch_every: number | null;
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
  /** What the command said. */
  output?: string;
  /** A created pull request, or a URL command's address. */
  url?: string;
}

export interface Cloned extends WriteResult {
  path: string;
  /** It's one of the workspace's repos now. */
  added: boolean;
}

/** A repo the person can reach on GitHub or GitLab. */
export interface ForgeRepo {
  name: string;
  about: string | null;
  private: boolean;
  fork: boolean;
  archived: boolean;
}

/** Why something didn't happen, in words, with git's own output. */
export interface Problem {
  message: string;
  output: string | null;
  /** Deleting branches: the ones with commits no other branch has. Nothing
   * was deleted then. */
  unmerged?: { name: string; commits: number }[];
  /** A checkout: the files whose local changes it would overwrite. Nothing
   * was checked out then; `stash: true` takes the changes along. */
  in_the_way?: string[];
  /** The person cancelled it. */
  cancelled?: boolean;
}

export interface Activity {
  id: string;
  ws: string;
  repo: string;
  title: string;
  /** The git command line. */
  /** The commands it ran, one a line; empty until the first starts. */
  command: string;
  /** Whether cancel stops it. */
  can_cancel: boolean;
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
  /** Why it can't be undone now, in words; null when it can. */
  why: string | null;
}

/** What `log` is asked for. */
export interface LogQuery {
  limit: number;
  order: 'topo' | 'date';
  scope: 'all' | 'head' | 'refs';
  /** With scope `refs`: full ref names. */
  refs: string[];
  /** With scope `all`: full names of the refs left out. */
  hide: string[];
  first_parent: boolean;
  reflog: boolean;
  /** A commit to list however old it is. */
  at: string;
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

// --- G6 and G7 (docs/plan/06-git-client.md, "G6 and G7 wire types") ---

export interface LfsFile {
  path: string;
  oid: string;
  downloaded: boolean;
}

export interface Lfs {
  installed: boolean;
  version: string | null;
  /** From .gitattributes (filter=lfs). */
  patterns: string[];
  files: LfsFile[];
}

export interface LfsLock {
  id: string;
  path: string;
  owner: string;
  locked_at: string;
}

export type FlowKind = 'feature' | 'release' | 'hotfix';

export interface Flow {
  initialized: boolean;
  main: string;
  develop: string;
  prefixes: { feature: string; release: string; hotfix: string };
  version_tag: string;
  active: { kind: FlowKind; name: string; branch: string }[];
}

export interface CommandInput {
  id: string;
  label: string;
  kind: 'text' | 'checkbox' | 'choice';
  options: string[];
  default: string;
}

export type CommandOn = 'repo' | 'commit' | 'branch' | 'file';

export interface CustomCommand {
  id: string;
  name: string;
  /** A shell command run in the checkout. */
  run: string | null;
  /** Or a URL to open. */
  url: string | null;
  on: CommandOn;
  confirm: boolean;
  inputs: CommandInput[];
  source: 'user' | 'repo';
}

export interface Commands {
  user: CustomCommand[];
  repo: CustomCommand[];
  user_file: string;
  repo_file: string | null;
  repo_trusted: boolean;
  /** Trust is for this exact content. */
  repo_hash: string | null;
  /** Shown before trusting. */
  repo_text: string | null;
  errors: string[];
}

export interface Stats {
  commits: number;
  ai_commits: number;
  /** Unix seconds. */
  first: number | null;
  last: number | null;
  /** Most commits first. */
  authors: { name: string; email: string; commits: number }[];
  /** 7, Monday first, author's local time. */
  weekdays: number[];
  /** 24, author's local time. */
  hours: number[];
  /** 'YYYY-MM', oldest first. */
  months: { month: string; commits: number; ai: number }[];
}

export interface IssueLink {
  /** A JS regex source. */
  pattern: string;
  /** A URL with $1 for the first group. */
  url: string;
}

export interface Forge {
  kind: 'github' | 'gitlab' | 'other' | null;
  host: string | null;
  owner: string | null;
  name: string | null;
  web_url: string | null;
  remote: string | null;
  cli: 'gh' | 'glab' | null;
  installed: boolean;
  signed_in: boolean | null;
  links: IssueLink[];
}

export interface Stale {
  into: string;
  merged: string[];
  gone: string[];
}

/** What to foresee: `rev` is what's merged, picked or reverted, or what a
 * rebase lands on (none: from the first commit); `revs` several commits, or
 * the ones a rebase plan keeps, in its order. */
export interface PredictAsk {
  op: 'merge' | 'rebase' | 'cherry-pick' | 'revert';
  rev?: string | null;
  revs?: string[];
  mainline?: number | null;
}

export interface Prediction {
  supported: boolean;
  clean: boolean;
  conflicts: string[];
  /** The commit a series stops at, counted from 1. */
  at: { sha: string; subject: string; step: number } | null;
  /** The commits replayed (0 for a merge), and how many were tried. */
  total: number;
  checked: number;
}

export interface PullRequest {
  number: number;
  title: string;
  head: string;
  base: string;
  author: string;
  state: string;
  draft: boolean;
  url: string;
  updated: string;
  review: string | null;
}

export type AgentId = 'claude' | 'codex';

export interface AiAgent {
  id: AgentId;
  name: string;
  installed: boolean;
}

/** An editor that would open, and what says so. */
export interface EditorUse {
  /** Null for a command written into the settings by hand. */
  id: string | null;
  name: string;
  why: 'setting' | 'core.editor' | 'VISUAL' | 'installed';
}

export interface Editors {
  setting: string | null;
  /** What "Open in editor" uses now, and what it would without the setting;
   * null: the system's own choice for text files. */
  uses: EditorUse | null;
  automatic: EditorUse | null;
  /** Why the settings can't be read. */
  problem: string | null;
  /** The settings file. */
  file: string;
  editors: { id: string; name: string; installed: boolean }[];
}

/** What a patch is made of, in the words `diff` takes. */
export interface PatchOf {
  from: DiffFrom;
  sha?: string;
  base?: string;
  index?: number;
  parent?: number;
}

/** A patch on its way to braidd: base64 when it isn't UTF-8. */
export type PatchText = { patch: string } | { base64: string };

export interface PatchCheck {
  /** `added` and `removed` are null for binary files. */
  files: { path: string; added: number | null; removed: number | null }[];
  /** Git's words when it doesn't fit the files here. */
  problem: string | null;
  /** It doesn't fit because its changes are here already. */
  here: boolean;
}

/** What helps to write a commit message. */
export interface MessageHelp {
  template: {
    path: string;
    /** What the message starts as. */
    text: string;
    /** The template's comment lines: advice git leaves out of the message. */
    notes: string;
    /** Why it can't be used. */
    problem: string | null;
  } | null;
  /** Messages of past commits here, whole, newest first. */
  recent: string[];
}

/** What an ignore pattern matches, before it's added. */
export interface IgnoreMatch {
  /** New files it hides (or shows again, for a pattern with `!`): the
   * first ones, and how many there are. */
  files: string[];
  count: number;
  /** Matching files git tracks already, which ignoring leaves alone. */
  tracked: number;
}
