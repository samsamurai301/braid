// What agents did, used and are about to collide over, in words and
// numbers (ADR-014): the copy and the sums the session view, the Usage tab,
// the inbox and the map share. No DOM here, so it's cheap to test.

import { api } from './api.ts';
import { duration, modelName } from './agents.ts';
import { formatCount, formatNumber } from './format.ts';
import type { Graph } from './graph.ts';
import type { Heat, Overlap, OverlapFile, OverlapLevel, OverlapSide, Session, Usage } from './types.ts';

// ---- What the routes answer ----

export type StepKind = 'read' | 'edit' | 'run' | 'search' | 'web' | 'agent' | 'other' | 'wait' | 'commit';

export interface Step {
  kind: StepKind;
  at: number;
  /** Null while it runs, and when its end was never seen. */
  ms: number | null;
  /** Calls folded into this step, and how many of them failed. */
  count: number;
  failed: number;
  files: string[];
  text: string | null;
  added: number;
  removed: number;
  /** A commit, and the repo it's in: a session can work in several. */
  sha?: string;
  repo?: string;
}

export interface Turn {
  id: number;
  start: number;
  /** Null while it goes on. */
  end: number | null;
  prompt: boolean;
  /** Milliseconds it waited for the person. */
  waited: number;
  usage: Usage | null;
  steps: Step[];
}

export interface TurnPage {
  /** Newest first. */
  turns: Turn[];
  more: number | null;
}

export interface SessionCommit {
  ws: string;
  repo: string;
  repo_name: string;
  sha: string;
  subject: string;
  lines: number;
  mixed: number;
  /** Unix milliseconds. */
  at: number;
}

export interface SessionFile {
  /** Within its repo when it is in one, whichever checkout it was. */
  path: string;
  repo: string | null;
  repo_name: string | null;
  added: number;
  removed: number;
  edits: number;
  last: number;
}

export interface SessionDetail {
  session: Session;
  ws: string | null;
  /** False when reading usage is switched off. */
  reading: boolean;
  /** The day the list prices were read. */
  prices_read: string;
  models: (Usage & { model: string })[];
  files: SessionFile[];
  commits: SessionCommit[];
  outcome: { written: number; committed: number; changed: number; pending: number };
}

export interface UsageShare {
  model: string;
  repo: string | null;
  repo_name: string | null;
  agent: string;
  usage: Usage;
}

export interface UsageDay {
  /** Unix milliseconds. */
  start: number;
  by: UsageShare[];
  /** Commits of that day with agents' lines, the lines as the agents wrote
   * them, and those a person changed first. */
  commits: number;
  lines: number;
  mixed: number;
}

export interface UsageSession {
  key: string;
  /** Null when Braid no longer has the session. */
  id: string | null;
  name: string | null;
  monogram: string | null;
  model: string | null;
  repo_name: string | null;
  started: number | null;
  last: number | null;
  added: number | null;
  removed: number | null;
  usage: Usage;
}

export interface Overview {
  reading: boolean;
  prices_read: string;
  /** When Braid's oldest usage is from. */
  first: number | null;
  days: UsageDay[];
  sessions: UsageSession[];
  session_count: number;
  elsewhere: Usage | null;
}

const at = (id: string) => `/v1/sessions/${encodeURIComponent(id)}`;

export const loadSession = (id: string): Promise<SessionDetail> => api<SessionDetail>(at(id));

export function loadTurns(id: string, before: number | null = null): Promise<TurnPage> {
  return api<TurnPage>(`${at(id)}/timeline?limit=20${before === null ? '' : `&before=${before}`}`);
}

export function loadUsage(ws: string, starts: number[]): Promise<Overview> {
  return api<Overview>(`/v1/usage?ws=${encodeURIComponent(ws)}&starts=${starts.join(',')}`);
}

// ---- Numbers ----

const plain = new Intl.NumberFormat('en');
const compact = new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 });

/** "9,120", "12.9K", "1.2M": in full until it stops being readable. */
export const tokens = (n: number): string => (n < 10_000 ? plain.format(n) : compact.format(n));

/** "$4.21" from millionths of a dollar; never "$0.00" for something. */
export function money(micro: number): string {
  const usd = micro / 1_000_000;
  if (micro > 0 && usd < 0.005) return 'under $0.01';
  if (usd >= 1000) return `$${plain.format(Math.round(usd))}`;
  return `$${usd.toFixed(2)}`;
}

/** What a usage comes to in a few words: the estimate, or the tokens when
 * no price is known. */
export function spent(u: Usage): string {
  if (u.cost === null) return `${tokens(u.output)} tokens written`;
  return `est. ${money(u.cost)}`;
}

/** The whole of it, for a title or a screen reader. */
export function spentInFull(u: Usage): string {
  const parts = [
    `${formatCount(u.output, 'token')} written`,
    `${formatCount(u.input + u.cache_write, 'token')} read`,
    `${formatCount(u.cache_read, 'token')} read again from the cache`,
  ];
  if (u.cost === null) parts.push('no price known');
  else parts.push(`${money(u.cost)} estimated at list price`);
  if (u.cost !== null && u.unpriced) parts.push(`${formatCount(u.unpriced, 'response')} left out: no price known`);
  return parts.join(', ');
}

const ZERO: Usage = { input: 0, output: 0, cache_read: 0, cache_write: 0, requests: 0, cost: null, unpriced: 0 };

/** Adds usages up. The cost stays null until one of them has a price. */
export function sum(list: Usage[]): Usage {
  const out = { ...ZERO };
  for (const u of list) {
    out.input += u.input;
    out.output += u.output;
    out.cache_read += u.cache_read;
    out.cache_write += u.cache_write;
    out.requests += u.requests;
    out.unpriced += u.unpriced;
    if (u.cost !== null) out.cost = (out.cost ?? 0) + u.cost;
  }
  return out;
}

/** "0.4 s", "12 s", "4 min 10 s", "2 h 5 min". */
export function took(ms: number): string {
  if (ms < 950) return `${Math.max(0.1, ms / 1000).toFixed(1)} s`;
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  if (s < 600 && s % 60) return `${Math.floor(s / 60)} min ${s % 60} s`;
  return duration(s * 1000);
}

/** "just now", "4 min ago", "3 h ago", for something in the last day. */
export function since(at: number, now: number): string {
  const ms = now - at;
  return ms < 60_000 ? 'just now' : `${duration(ms < 3_600_000 ? ms : Math.floor(ms / 3_600_000) * 3_600_000)} ago`;
}

// ---- The Agents lens ----

const MIN = 60_000;
/** How long ago an agent wrote here, most recent first: lens steps 5 to 1. */
export const HEAT_AGES: { ms: number; label: string }[] = [
  { ms: 5 * MIN, label: '5 min' },
  { ms: 30 * MIN, label: '30 min' },
  { ms: 120 * MIN, label: '2 h' },
  { ms: 480 * MIN, label: '8 h' },
  { ms: 1440 * MIN, label: '24 h' },
];

/** 5 for the last five minutes, down to 1 for the last day, else 0. */
export function heatStep(at: number, now: number): 0 | 1 | 2 | 3 | 4 | 5 {
  const i = HEAT_AGES.findIndex((a) => now - at <= a.ms);
  return (i < 0 ? 0 : 5 - i) as 0 | 1 | 2 | 3 | 4 | 5;
}

/** When the colour of one of these next changes, in milliseconds from now. */
export function nextFade(times: Iterable<number>, now: number): number | null {
  let best: number | null = null;
  for (const at of times) {
    const age = HEAT_AGES.find((a) => now - at <= a.ms);
    if (!age) continue;
    const left = at + age.ms - now + 1;
    if (best === null || left < best) best = left;
  }
  return best;
}

/** "Claude Code 4 min ago, Codex 2 h ago · +38 −6" */
export function heatWords(h: Heat | undefined, now: number): string {
  if (!h || heatStep(h.at, now) === 0) return 'No agent wrote here in 24 h';
  const who = h.by.map((t) => `${t.name} ${since(t.at, now)}`);
  if (h.sessions > h.by.length) who.push(`${h.sessions - h.by.length} more`);
  return `${who.join(', ')} · +${plain.format(h.added)} −${plain.format(h.removed)}`;
}

// ---- Overlaps ----

const RANK: Record<OverlapLevel, number> = { file: 0, folder: 1, lines: 2, conflict: 3 };

/** It calls for attention: not merely the same file, and not dismissed. */
export const loud = (o: Overlap): boolean => o.level !== 'file' && !o.dismissed;

/** Worst first, then the newest. */
export const worstFirst = (a: Overlap, b: Overlap): number => RANK[b.level] - RANK[a.level] || b.since - a.since;

export const tone = (l: OverlapLevel): 'crit' | 'warn' | null =>
  l === 'conflict' ? 'crit' : l === 'file' ? null : 'warn';

/** The badge's word. */
export const LEVEL: Record<OverlapLevel, string> = {
  conflict: 'Conflict',
  lines: 'Same lines',
  folder: 'Same folder',
  file: 'Same file',
};

/** What it means for the person. */
export const MEANING: Record<OverlapLevel, string> = {
  conflict: 'Git can’t merge these two versions.',
  lines: 'They change the same lines. This git can’t try the merge, so it may conflict.',
  folder: 'Both are working in one folder right now, so one can overwrite the other.',
  file: 'In different places: git merges them.',
};

/** "lines 40–58", "line 7"; empty when it's about the whole file. */
export function lineWords(ranges: [number, number][]): string {
  if (!ranges.length) return '';
  const one = (r: [number, number]) => (r[0] === r[1] ? `${r[0]}` : `${r[0]}–${r[1]}`);
  const shown = ranges.slice(0, 3).map(one);
  const more = ranges.length - shown.length;
  const single = ranges.length === 1 && ranges[0]?.[0] === ranges[0]?.[1];
  return `${single ? 'line' : 'lines'} ${shown.join(', ')}${more > 0 ? ` and ${more} more` : ''}`;
}

type Named = Pick<Session, 'id' | 'name'> & Partial<Pick<Session, 'model' | 'started'>>;

/** An agent by name, with its model or its start when the other agent has
 * the same name. */
function toldApart(id: string | undefined, from: string | undefined, sessions: Named[]): string | null {
  const s = sessions.find((x) => x.id === id);
  const other = sessions.find((x) => x.id === from);
  if (!s) return null;
  if (s.name !== other?.name) return s.name;
  if (s.model && s.model !== other.model) return `${s.name} (${modelName(s.model)})`;
  if (!s.started) return s.name;
  return `${s.name} (since ${new Date(s.started).toLocaleTimeString('en', { hour: '2-digit', minute: '2-digit', hour12: false })})`;
}

/** "+120 −14", without a side that is nothing. */
export function plusMinus(added: number, removed: number): string {
  return [added && `+${formatNumber(added)}`, removed && `−${formatNumber(removed)}`].filter(Boolean).join(' ') || '±0';
}

/** "Claude Code (cart)": an agent and its checkout. Without one, only that
 * something changed there: Braid doesn't guess who. */
export function sideWords(s: OverlapSide, sessions: Named[]): string {
  const names = s.sessions.map((id) => sessions.find((x) => x.id === id)?.name).filter((n) => n !== undefined);
  if (!names[0]) return `changes in ${s.name}`;
  const more = names.length - 1;
  return `${names[0]}${more ? ` and ${more} more` : ''} (${s.name})`;
}

const capital = (s: string): string => s.charAt(0).toUpperCase() + s.slice(1);

/** The parts of "Claude Code (wt-2) and Codex (wt-3) both change
 * `useCart.ts`, lines 40–58, and 2 more files", with the path apart so it
 * can be set as code. */
export function overlapWords(o: Overlap, sessions: Named[]): { who: string; path: string; rest: string } {
  const f = o.files[0];
  const who =
    o.level === 'folder'
      ? `${toldApart(o.a.sessions[0], o.b.sessions[0], sessions) ?? 'An agent'} and ${toldApart(o.b.sessions[0], o.a.sessions[0], sessions) ?? 'an agent'} both edit`
      : `${capital(sideWords(o.a, sessions))} and ${sideWords(o.b, sessions)} both change`;
  const same = f && lineWords(f.a) === lineWords(f.b) ? lineWords(f.a) : '';
  const more = o.count - 1;
  return {
    who,
    path: f?.path ?? '',
    rest: `${same ? `, ${same}` : ''}${more > 0 ? `${same ? ',' : ''} and ${formatCount(more, 'more file')}` : ''}`,
  };
}

/** The same as one sentence, for a name or a title. */
export function overlapSentence(o: Overlap, sessions: Named[]): string {
  const w = overlapWords(o, sessions);
  return `${LEVEL[o.level]}: ${w.who} ${w.path}${w.rest}`;
}

/** Where a file's two versions meet, side by side, when the lines differ. */
export function meetWords(o: Overlap, f: OverlapFile): string {
  const a = lineWords(f.a);
  const b = lineWords(f.b);
  if (!a && !b) return 'the whole file';
  if (a === b) return a;
  return [a && `${a} in ${o.a.name}`, b && `${b} in ${o.b.name}`].filter(Boolean).join(', ');
}

/** The loud overlaps a session is part of, worst first. */
export const overlapsOf = (list: Overlap[], session: string): Overlap[] =>
  list.filter((o) => loud(o) && (o.a.sessions.includes(session) || o.b.sessions.includes(session))).sort(worstFirst);

/** The other side of an overlap, seen from a session. */
export function against(o: Overlap, session: string, sessions: Named[]): string {
  const other = o.a.sessions.includes(session) ? o.b : o.a;
  if (o.level === 'folder') return toldApart(other.sessions[0], session, sessions) ?? 'another agent';
  return sideWords(other, sessions);
}

/** Where each loud overlap shows on the map: the deepest region of its file
 * that's loaded, with the worst of what meets there. */
export function overlapRegions(graph: Graph, list: Overlap[]): Map<string, 'warn' | 'crit'> {
  const out = new Map<string, 'warn' | 'crit'>();
  for (const o of list) {
    if (!loud(o)) continue;
    for (const f of o.files) {
      const t = tone(f.level);
      const id = t && f.target.findLast((n) => graph.nodes.has(n));
      if (id && out.get(id) !== 'crit') out.set(id, t);
    }
  }
  return out;
}

/** The chip on a region: what meets inside it, in a word or two. */
export function chipWords(list: Overlap[]): string {
  const worst = [...list].sort(worstFirst)[0];
  if (!worst) return '';
  const same = list.filter((o) => o.level === worst.level).length;
  if (list.length === 1) return LEVEL[worst.level];
  return worst.level === 'conflict' && same === list.length ? `${same} conflicts` : `${list.length} overlaps`;
}

// ---- The timeline ----

/** "2 files", "14 commands": what a turn came to, in the order that says
 * most about it. */
export function digest(t: Turn): string {
  const of = (k: StepKind) => t.steps.filter((s) => s.kind === k);
  const calls = (k: StepKind) => of(k).reduce((n, s) => n + s.count, 0);
  const parts: string[] = [];
  const commits = of('commit').length;
  if (commits) parts.push(formatCount(commits, 'commit'));
  const edited = new Set(of('edit').flatMap((s) => s.files));
  if (edited.size) parts.push(`edited ${formatCount(edited.size, 'file')}`);
  else if (calls('edit')) parts.push(formatCount(calls('edit'), 'edit'));
  const ran = calls('run');
  if (ran) {
    const failed = of('run').reduce((n, s) => n + s.failed, 0);
    parts.push(`ran ${formatCount(ran, 'command')}${failed ? `, ${failed} failed` : ''}`);
  }
  // Reading and searching only say something when there's nothing else.
  if (!parts.length) {
    const read = new Set(of('read').flatMap((s) => s.files));
    const n = read.size || calls('read');
    if (n) parts.push(`read ${formatCount(n, 'file')}`);
    if (calls('search')) parts.push(`searched ${calls('search') === 1 ? 'once' : `${calls('search')} times`}`);
    if (calls('web')) parts.push(formatCount(calls('web'), 'web request'));
    if (calls('agent')) parts.push(`started ${formatCount(calls('agent'), 'subagent')}`);
    if (calls('other')) parts.push(formatCount(calls('other'), 'other tool call'));
  }
  return parts.length ? capital(parts.join(' · ')) : t.end === null ? 'Thinking' : 'Answered without using a tool';
}

/** Lines a turn's edits added and removed. */
export function turnLines(t: Turn): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const s of t.steps) {
    if (s.kind !== 'edit') continue;
    added += s.added;
    removed += s.removed;
  }
  return { added, removed };
}

const times = (n: number): string => (n > 1 ? ` ${n} times` : '');

/** One step: the words, what's set as code, and the words after it. */
export function stepWords(s: Step): { say: string; code: string | null; rest: string } {
  const one = s.files.length === 1 ? (s.files[0] ?? null) : null;
  switch (s.kind) {
    case 'read':
      if (one) return { say: 'Read', code: one, rest: times(s.count) };
      return { say: `Read ${formatCount(s.files.length || s.count, 'file')}`, code: null, rest: '' };
    case 'edit':
      if (one) return { say: 'Edited', code: one, rest: times(s.count) };
      return { say: `Edited ${s.files.length ? formatCount(s.files.length, 'file') : 'files'}`, code: null, rest: times(s.count) };
    case 'run':
      return s.text ? { say: 'Ran', code: s.text, rest: times(s.count) } : { say: 'Ran a command', code: null, rest: times(s.count) };
    case 'search':
      return { say: 'Searched the code', code: null, rest: times(s.count) };
    case 'web':
      return s.text ? { say: 'Opened', code: s.text, rest: times(s.count) } : { say: 'Searched the web', code: null, rest: times(s.count) };
    case 'agent':
      return { say: s.count > 1 ? `Started ${s.count} subagents` : 'Started a subagent', code: null, rest: '' };
    case 'wait':
      return { say: s.ms === null ? 'Waiting for you' : 'Waited for you', code: null, rest: s.text ? ` · ${s.text}` : '' };
    case 'commit':
      return { say: 'Committed', code: s.sha?.slice(0, 7) ?? null, rest: s.text ? ` ${s.text}` : '' };
    case 'other':
      return { say: 'Used', code: s.text || 'a tool', rest: times(s.count) };
  }
}

/** A newer first page over what's shown: older turns stay, unless the new
 * page no longer reaches them (then there'd be a gap). */
export function mergeTurns(shown: TurnPage | null, fresh: TurnPage): TurnPage {
  const oldest = fresh.turns[fresh.turns.length - 1]?.id;
  if (!shown || oldest === undefined) return fresh;
  const older = shown.turns.filter((t) => t.id < oldest);
  const reaches = shown.turns.some((t) => t.id >= oldest);
  if (!older.length || !reaches) return fresh;
  return { turns: [...fresh.turns, ...older], more: shown.more };
}

// ---- The overview ----

/** Where each of the last `n` local days starts, oldest first. Midnight by
 * the calendar, so a day with a clock change keeps its own length. */
export function dayStarts(n: number, now: Date = new Date()): number[] {
  return Array.from({ length: n }, (_, i) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() - (n - 1 - i)).getTime(),
  );
}

export type Split = 'model' | 'repo' | 'agent';
export type Measure = 'cost' | 'output';

const AGENTS: Record<string, string> = { 'claude-code': 'Claude Code', codex: 'Codex' };

export interface Series {
  key: string;
  label: string;
  usage: Usage;
  /** Its part of each day, in the measure's own unit. */
  days: number[];
}

export const measured = (u: Usage, m: Measure): number => (m === 'cost' ? (u.cost ?? 0) : u.output);

/** Usage per day grouped one way, most used first; what's left over past
 * `keep` folds into one row, so nothing is dropped without saying so. */
export function split(days: UsageDay[], by: Split, m: Measure, keep = 6): Series[] {
  const groups = new Map<string, { label: string; days: Usage[][] }>();
  days.forEach((d, i) => {
    for (const s of d.by) {
      const key = by === 'model' ? s.model : by === 'agent' ? s.agent : (s.repo ?? '');
      const label =
        by === 'model' ? modelName(s.model) : by === 'agent' ? (AGENTS[s.agent] ?? s.agent) : (s.repo_name ?? 'Outside its repos');
      let g = groups.get(key);
      if (!g) {
        g = { label, days: days.map(() => []) };
        groups.set(key, g);
      }
      g.days[i]?.push(s.usage);
    }
  });
  const all = [...groups].map(([key, g]) => {
    const each = g.days.map(sum);
    return { key, label: g.label, usage: sum(each), days: each.map((u) => measured(u, m)) };
  });
  all.sort((a, b) => measured(b.usage, m) - measured(a.usage, m) || b.usage.output - a.usage.output || (a.label < b.label ? -1 : 1));
  if (all.length <= keep) return all;
  const rest = all.slice(keep - 1);
  return [
    ...all.slice(0, keep - 1),
    {
      key: '…',
      label: `${rest.length} more`,
      usage: sum(rest.map((r) => r.usage)),
      days: days.map((_, i) => rest.reduce((n, r) => n + (r.days[i] ?? 0), 0)),
    },
  ];
}

/** The next round number up: 1, 2, 2.5 or 5 times a power of ten. */
export function niceMax(v: number): number {
  if (v <= 0) return 1;
  const p = 10 ** Math.floor(Math.log10(v));
  return ([1, 2, 2.5, 5, 10].find((k) => k * p >= v) ?? 10) * p;
}
