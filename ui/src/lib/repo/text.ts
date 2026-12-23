// Words for the Repository view: status letters, counts, labels for
// actions with numbers in them, and small formatting.

import type { ChangeStatus, Code, FileStatus, RefLabel, RepoOp, RepoState, Signature } from './types.ts';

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

/** The last messages committed in this repo, newest first. */
const RECENT = 'braid.recent-messages';
export function recentMessages(repo: string): string[] {
  try {
    const all = JSON.parse(localStorage.getItem(RECENT) ?? '{}') as Record<string, string[]>;
    return all[repo] ?? [];
  } catch {
    return [];
  }
}

export function rememberMessage(repo: string, message: string): void {
  try {
    const all = JSON.parse(localStorage.getItem(RECENT) ?? '{}') as Record<string, string[]>;
    const list = [message, ...(all[repo] ?? []).filter((m) => m !== message)].slice(0, 20);
    all[repo] = list;
    localStorage.setItem(RECENT, JSON.stringify(all));
  } catch {
    // Not remembered; nothing else changes.
  }
}

/** Subject and description as one commit message. */
export function joinMessage(subject: string, body: string): string {
  const s = subject.trim();
  const b = body.replace(/\s+$/, '');
  return b.trim() ? `${s}\n\n${b}` : s;
}

export function splitMessage(message: string): { subject: string; body: string } {
  const [first = '', ...rest] = message.replace(/\r\n/g, '\n').split('\n');
  return { subject: first, body: rest.join('\n').replace(/^\n+/, '') };
}
