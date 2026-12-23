// Lenses colour the map; they never move it.

export type LensId = 'changes' | 'ai' | 'agents';

export interface Lens {
  id: LensId;
  label: string;
  legend: string;
  measured: string;
}

export const LENSES: Lens[] = [
  {
    id: 'changes',
    label: 'Changes',
    legend: 'lines changed in 24 h',
    measured:
      'Lines added plus removed in the last 24 hours, committed or not. A new file counts all its lines. Folders and repos add up what they hold.',
  },
  {
    id: 'ai',
    label: 'AI share',
    legend: 'who wrote most of each file',
    measured:
      'Each file takes the pattern of whoever wrote most of its lines now: an agent (captured from its hooks, or from another tool’s Git AI notes), an agent and then a person, or a person on evidence. Lines without evidence are unknown, and a file that is mostly unknown stays hollow; unknown is never counted as human. Closed folders show what they hold.',
  },
  {
    id: 'agents',
    label: 'Agents',
    legend: 'since an agent last wrote there',
    measured:
      'How long ago an agent last wrote in each file, from its own hooks. Reading doesn’t count. Work in a worktree shows on the repo’s own files. Folders and repos take their most recent file. Plain regions had none in 24 hours.',
  },
];

export type Authorship = 'ai' | 'mixed' | 'human' | 'unknown';

/** The four kinds, in the order the legend and ribbons show them. */
export const AUTHORSHIP: { kind: Authorship; label: string; title: string }[] = [
  { kind: 'ai', label: 'Agent', title: 'Written by an agent' },
  { kind: 'mixed', label: 'Agent, then a person', title: 'Written by an agent, then changed by a person' },
  { kind: 'human', label: 'Person', title: 'Written by a person, on evidence' },
  { kind: 'unknown', label: 'Unknown', title: 'No evidence; never counted as human' },
];

export interface AuthorCounts {
  lines: number;
  ai: number;
  mixed: number;
  human: number;
}

export function unknownLines(n: AuthorCounts): number {
  return Math.max(0, n.lines - n.ai - n.mixed - n.human);
}

/** Whoever wrote most of the lines. Unknown wins a tie: it is never hidden. */
export function authorship(n: AuthorCounts): Authorship {
  const counts: [Authorship, number][] = [
    ['unknown', unknownLines(n)],
    ['human', n.human],
    ['mixed', n.mixed],
    ['ai', n.ai],
  ];
  let best: [Authorship, number] = ['unknown', -1];
  for (const c of counts) if (c[1] > best[1]) best = c;
  return best[1] > 0 ? best[0] : 'unknown';
}

/** Whole percent of lines in a kind, for copy like "38% by agents". */
export function percent(part: number, total: number): number {
  return total > 0 ? Math.round((part / total) * 100) : 0;
}

/** Lower bounds of lens steps 1 to 5, in lines changed. */
export const CHANGE_STEPS = [1, 5, 20, 80, 320] as const;

/** 0 for no change, else 1–5: more is always darker. */
export function changeStep(lines: number): 0 | 1 | 2 | 3 | 4 | 5 {
  let step = 0;
  for (const t of CHANGE_STEPS) if (lines >= t) step++;
  return step as 0 | 1 | 2 | 3 | 4 | 5;
}
