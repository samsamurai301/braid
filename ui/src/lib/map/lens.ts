// Lenses colour the map; they never move it.

export type LensId = 'changes' | 'ai' | 'agents';

export interface Lens {
  id: LensId;
  label: string;
  /** Why it can't be used yet, if it can't. */
  unavailable?: string;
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
    unavailable: 'Arrives with agent capture',
    legend: 'share of lines written by agents',
    measured: 'Needs provenance, which arrives with agent capture.',
  },
  {
    id: 'agents',
    label: 'Agents',
    unavailable: 'Arrives with agent capture',
    legend: 'agent activity',
    measured: 'Needs agent sessions, which arrive with agent capture.',
  },
];

/** Lower bounds of lens steps 1 to 5, in lines changed. */
export const CHANGE_STEPS = [1, 5, 20, 80, 320] as const;

/** 0 for no change, else 1–5: more is always darker. */
export function changeStep(lines: number): 0 | 1 | 2 | 3 | 4 | 5 {
  let step = 0;
  for (const t of CHANGE_STEPS) if (lines >= t) step++;
  return step as 0 | 1 | 2 | 3 | 4 | 5;
}
