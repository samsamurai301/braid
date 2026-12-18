// The words for a conflict prediction (git merge-tree, run by braidd).

import type { Tone } from './dialogs.ts';
import { plural } from './text.ts';

type Op = 'merge' | 'cherry-pick' | 'revert';

/** The sentence for a prediction. */
export function predictionText(op: Op, rev: string, into: string, p: { supported: boolean; clean: boolean; conflicts: string[] }): { text: string; tone: Tone | undefined } {
  if (!p.supported) return { text: '', tone: undefined };
  if (p.clean) return { text: 'No conflicts expected.', tone: 'ok' };
  if (/^[0-9a-f]{40}$/.test(rev)) rev = rev.slice(0, 7);
  const verb = op === 'merge' ? `Merging ${rev} into ${into}` : op === 'cherry-pick' ? `Cherry-picking ${rev} onto ${into}` : `Reverting ${rev}`;
  const n = p.conflicts.length;
  const list = p.conflicts.slice(0, 4).join(', ') + (n > 4 ? `, and ${n - 4} more` : '');
  return { text: `${verb} will conflict in ${plural(n, 'file')}: ${list}.`, tone: 'warn' };
}
