// Words for the Repository view: status letters, counts, labels for
// actions with numbers in them, and small formatting.

import type { ChangeStatus, Code, CommitAuthorship, FileStatus, Grade, RefLabel, RepoBrief, RepoOp, RepoState, Signature, SubmoduleMove } from './types.ts';

export const short = (sha: string | null | undefined): string => (sha ? sha.slice(0, 7) : '');

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${new Intl.NumberFormat('en').format(n)} ${n === 1 ? one : many}`;
}

const WORDS: Record<string, string> = {
  M: 'Modified',
  A: 'Added',
  D: 'Deleted',
  R: 'Renamed',
  C: 'Copied',
  T: 'Type changed',
  U: 'Conflicted',
  '?': 'New',
};

export const statusWord = (c: Code | ChangeStatus): string => WORDS[c] ?? 'Changed';

/** The letter shown in file lists: N for new (untracked), else git's. */
export const statusLetter = (c: Code | ChangeStatus): string => (c === '?' ? 'N' : c);

export function splitPath(p: string): { dir: string; name: string } {
  const i = p.lastIndexOf('/');
  return i < 0 ? { dir: '', name: p } : { dir: p.slice(0, i + 1), name: p.slice(i + 1) };
}

/** Files with changes not staged yet (untracked included). */
export const unstaged = (files: FileStatus[]): FileStatus[] =>
  files.filter((f) => !f.conflict && (f.work !== '.' || f.index === '?'));

/** Files with staged changes. */
export const staged = (files: FileStatus[]): FileStatus[] =>
  files.filter((f) => !f.conflict && f.index !== '.' && f.index !== '?');

export const conflicted = (files: FileStatus[]): FileStatus[] => files.filter((f) => !!f.conflict);

/** "Push 3 commits to origin/main", "Push to origin/main". */
export function pushLabel(ahead: number, target: string | null): string {
  const where = target ? ` to ${target}` : '';
  return ahead > 0 ? `Push ${plural(ahead, 'commit')}${where}` : `Push${where}`;
}

export function pullLabel(behind: number, from: string | null): string {
  const where = from ? ` from ${from}` : '';
  return behind > 0 ? `Pull ${plural(behind, 'commit')}${where}` : `Pull${where}`;
}

/** "Stage 2 lines", "Discard 1 line". */
export function linesLabel(verb: string, n: number): string {
  return `${verb} ${plural(n, 'line')}`;
}

/** The operation banner's sentence, with branch names, never ours and theirs. */
export function opSentence(state: RepoState): string {
  const op: RepoOp | null = state.op;
  if (!op) return '';
  const here = state.head.branch ?? `the commit ${short(state.head.sha)}`;
  const incoming = op.label ?? short(op.onto) ?? 'another branch';
  const n = state.counts.conflicted;
  const tail = n ? `: ${plural(n, 'file has', 'files have')} conflicts.` : '.';
  switch (op.kind) {
    case 'merge':
      return `Merging ${incoming} into ${here}${tail}`;
    case 'rebase': {
      const step = op.step && op.total ? `, step ${op.step} of ${op.total}` : '';
      const from = op.onto ? `onto ${incoming}` : 'from the first commit';
      return `Rebasing ${op.head_name ?? here} ${from}${step}${tail}`;
    }
    case 'cherry-pick':
      return `Cherry-picking ${incoming} onto ${here}${tail}`;
    case 'revert':
      return `Reverting ${incoming} on ${here}${tail}`;
    case 'bisect':
      if (op.onto) return `Bisect found it: ${short(op.onto)} “${op.message ?? ''}” is where it changed.`;
      if (op.total) return `Only skipped commits are left: it changed in one of ${op.total}. Mark one of them good or bad to go on.`;
      if (op.waits_for === 'good') return `Bisecting: ${short(state.head.sha)} is marked bad. Now mark an older commit that still worked as good, from its menu in the list.`;
      if (op.waits_for === 'bad') return `Bisecting: ${short(state.head.sha)} is marked good. Now mark a later commit where it’s wrong as bad, from its menu in the list.`;
      return `Bisecting: mark ${short(state.head.sha)} good or bad to narrow it down.`;
  }
}

/** "line 4", "lines 4–9", with where they were counted when that's not HEAD. */
export function spotText(at: { from: number; to: number; rev: string }): string {
  const lines = at.from === at.to ? `line ${at.from}` : `lines ${at.from}–${at.to}`;
  if (at.rev === 'WORK') return `${lines} on disk`;
  if (at.rev === 'INDEX') return `${lines} as staged`;
  return at.rev === 'HEAD' ? lines : `${lines} at ${short(at.rev)}`;
}

/** What to say when a write stopped part-way: on conflicts, or at a commit
 * the person chose to edit. */
export function stopText(title: string, conflicts: number): string {
  return conflicts
    ? `${title} stopped: ${plural(conflicts, 'file has', 'files have')} conflicts. Resolve them, then continue.`
    : `${title} stopped part-way. Change what you need to, then continue or abort.`;
}

/** What aborting does, naming the branch it puts back (a rebase works on a
 * detached HEAD, so HEAD has no name then). */
export function abortText(state: RepoState): string {
  const kind = state.op?.kind ?? 'operation';
  const what = state.op?.head_name ?? state.head.branch ?? 'HEAD';
  return `Abort the ${kind}? ${what} goes back to where it was before it started, and what you’ve resolved or changed since is lost.`;
}

/** What a commit's or tag's signature is worth, with a tone that always
 * goes with the words; null when there is none. */
export function signatureWords(s: Signature | undefined): { tone: 'ok' | 'warn' | 'crit'; text: string } | null {
  if (!s || s.status === 'none') return null;
  if (s.status === 'good') return { tone: 'ok', text: `Signed by ${s.signer ?? s.key ?? 'a known key'}` };
  if (s.status === 'bad') return { tone: 'crit', text: 'Bad signature' };
  const words = { unknown: 'Signed with a key git can’t check', expired: 'Signed with an expired key', revoked: 'Signed with a revoked key', error: 'Signature can’t be checked' };
  return { tone: 'warn', text: words[s.status] };
}

/** Two letters for an author, as an avatar. No pictures are fetched. */
export function monogram(name: string): string {
  const words = name
    .replace(/[^\p{L}\p{N} ]/gu, ' ')
    .split(/\s+/)
    .filter(Boolean);
  const a = words[0]?.[0] ?? '?';
  const b = words.length > 1 ? (words[words.length - 1]?.[0] ?? '') : (words[0]?.[1] ?? '');
  return (a + b).toUpperCase();
}

export function dateTime(unixSeconds: number): string {
  return new Date(unixSeconds * 1000).toLocaleString('en', {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

/** A ref label's words, for screen readers. */
export function refWords(l: RefLabel): string {
  switch (l.kind) {
    case 'head':
      return 'HEAD';
    case 'branch':
      return l.current ? `current branch ${l.name}` : `branch ${l.name}`;
    case 'remote':
      return `remote branch ${l.name}`;
    case 'tag':
      return `tag ${l.name}`;
    case 'stash':
      return l.name;
    case 'bisect-good':
    case 'bisect-bad':
    case 'bisect-skip':
      return `marked ${l.name} in the bisect`;
  }
}

/** Branch names git refuses, checked before braidd is asked (braidd checks
 * again with `git check-ref-format`). */
export function badRefName(name: string): string | null {
  const n = name.trim();
  if (!n) return 'Name it.';
  if (/\s/.test(n)) return 'Names can’t contain spaces.';
  if (n.startsWith('-')) return 'Names can’t start with a dash.';
  if (/\.\.|@\{|[~^:?*[\\]|\/\/|\/$|^\/|\.lock$|\.$/.test(n)) return 'Git doesn’t allow that name.';
  return null;
}

/** Spaces become dashes, as Fork does when naming a branch. */
export const refName = (s: string): string => s.trim().replace(/\s+/g, '-');

/** Where a file was before, when the side shown is a rename or a copy: a
 * diff of the new path alone reads as a whole new file. */
export function renamedFrom(files: FileStatus[], path: string, side: 'work' | 'index'): string | null {
  const f = files.find((x) => x.path === path);
  if (!f?.orig) return null;
  const code = side === 'work' ? f.work : f.index;
  return code === 'R' || code === 'C' ? f.orig : null;
}

/** `3 commits only in feat/x, 1 only in main`. */
export function compareNote(c: { from: { name: string }; to: { name: string } | null; onlyFrom: number; onlyTo: number }): string {
  if (!c.to) return '';
  const parts = [
    { n: c.onlyTo, name: c.to.name },
    { n: c.onlyFrom, name: c.from.name },
  ].filter((p) => p.n > 0);
  if (!parts.length) return 'The same commit';
  return parts.map((p, i) => `${i ? p.n : plural(p.n, 'commit')} only in ${p.name}`).join(', ');
}

export interface TabInfo {
  branch: string | null;
  changed: number;
}

/** How many activities run for this repo, or for the whole workspace: a
 * clone, or a fetch of every repo, belongs to none. */
export function runningCount(list: { state: string; repo: string }[], repo: string | null): number {
  return list.filter((a) => a.state === 'running' && (!a.repo || a.repo === repo)).length;
}

/** What a repo's tab says. The shown repo's own state wins (it may be one
 * of its worktrees); any other repo's comes from its brief. */
export function tabInfo(shown: { state: RepoState; files: number } | null, brief: RepoBrief | undefined, mapped: string | null): TabInfo {
  if (shown) return { branch: shown.state.head.branch ?? short(shown.state.head.sha), changed: shown.files };
  if (brief) return { branch: brief.branch ?? (brief.sha ? short(brief.sha) : null), changed: brief.changed };
  return { branch: mapped, changed: 0 };
}

/** A share in whole percent, never 100 or 0 for almost all or nearly none. */
export function sharePercent(part: number, total: number): string {
  if (part <= 0 || total <= 0) return '0%';
  if (part < total && part / total > 0.995) return 'over 99%';
  return part / total < 0.005 ? 'under 1%' : `${Math.round((part / total) * 100)}%`;
}

/** Who wrote what a commit adds, in a sentence. */
export function shareWords(a: CommitAuthorship, merge = false): string {
  const total = a.ai + a.mixed + a.human + a.unknown;
  const by = a.agents.length ? a.agents.join(' and ') : 'an agent';
  const unknown = `no evidence for ${plural(a.unknown, 'line')}`;
  if (total === a.unknown) return `Unknown: ${unknown} this commit adds.`;
  const parts: string[] = [];
  if (a.ai) {
    const how = merge ? plural(a.ai, 'line') : `${sharePercent(a.ai, total)} of the added lines (${a.ai.toLocaleString('en')} of ${total.toLocaleString('en')})`;
    parts.push(`${how} by ${by}`);
  }
  if (a.mixed) parts.push(`${plural(a.mixed, 'line')} by ${a.ai ? 'an agent' : by}, then changed by a person`);
  if (a.human) parts.push(`${plural(a.human, 'line')} by ${a.people.length ? a.people.join(' and ') : 'a person'}`);
  if (a.unknown) parts.push(unknown);
  const said = parts.join('; ');
  const own = merge ? ' in the merge itself. The commits it brings in say who wrote theirs' : '';
  return `${said.charAt(0).toUpperCase()}${said.slice(1)}${own}.`;
}

/** What an evidence grade stands for. */
export function gradeWords(g: Grade): string {
  const words: Record<Grade, string> = {
    A: 'captured from the agent',
    B: 'observed during a live session',
    C: 'imported from another tool',
    D: 'a weak signal',
    U: 'none',
  };
  return `Evidence grade ${g}: ${words[g]}`;
}

/** `12.4 KB`, in units of 1,024 as git counts them. */
export function byteSize(n: number): string {
  if (n < 1024) return plural(n, 'byte');
  const units = ['KB', 'MB', 'GB', 'TB'];
  let v = n / 1024;
  let u = 0;
  while (v >= 1023.95 && u < units.length - 1) {
    v /= 1024;
    u++;
  }
  return `${v < 100 ? v.toFixed(1).replace(/\.0$/, '') : Math.round(v)} ${units[u]}`;
}

/** What a binary file's sizes say, when its content can't be shown. */
export function binaryWords(f: { status: string; old_size: number | null; new_size: number | null }): string {
  const [a, b] = [f.old_size, f.new_size];
  if (a === null && b === null) return 'Binary file: no text to compare.';
  if (a === null) return `New binary file, ${byteSize(b ?? 0)}.`;
  if (b === null) return `Deleted binary file. It was ${byteSize(a)}.`;
  if (a === b) return `Binary file, still ${byteSize(a)}, with other content.`;
  const d = Math.abs(b - a);
  return `Binary file: ${byteSize(a)} before, ${byteSize(b)} after (${byteSize(d)} ${b > a ? 'larger' : 'smaller'}).`;
}

/** What happened to a submodule, in a sentence. */
export function submoduleWords(m: SubmoduleMove): string {
  if (!m.old) return `A new submodule, at ${short(m.new ?? '')}.`;
  if (!m.new) return `The submodule is removed. It was at ${short(m.old)}.`;
  if (m.old === m.new) return `The submodule stays at ${short(m.old)}.`;
  if (m.missing) return 'The submodule moves to another commit. Update it here to list the commits between.';
  if (!m.removed.length) return 'The submodule moves forward.';
  return m.added.length ? 'The submodule moves to another line of history.' : 'The submodule moves back.';
}
