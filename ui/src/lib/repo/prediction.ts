// The words for a conflict prediction (git merge-tree, run by braidd).

import type { Tone } from './dialogs.ts';
import { plural, short } from './text.ts';
import type { PredictAsk, Prediction } from './types.ts';

/** The sentence for a prediction. `what` is merged, picked or reverted, or
 * what a rebase lands on (null: it starts from the first commit); `into` is
 * the branch it happens on. */
export function predictionText(op: PredictAsk['op'], what: string | null, into: string, p: Prediction): { text: string; tone: Tone | undefined } {
  if (!p.supported) return { text: '', tone: undefined };
  if (op === 'rebase' && !p.total) return { text: `${into} has no commits of its own to replay.`, tone: undefined };
  if (p.clean) {
    const part = p.checked < p.total ? ` in the first ${p.checked} of ${p.total} commits` : '';
    return { text: `No conflicts expected${part}.`, tone: 'ok' };
  }
  const name = what && /^[0-9a-f]{40}$/.test(what) ? short(what) : what;
  const doing = {
    merge: `Merging ${name} into ${into}`,
    rebase: name ? `Rebasing ${into} onto ${name}` : `Rebasing ${into} from the first commit`,
    'cherry-pick': `Cherry-picking ${name} onto ${into}`,
    revert: `Reverting ${name}`,
  }[op];
  const n = p.conflicts.length;
  const files = `${plural(n, 'file')}: ${p.conflicts.slice(0, 4).join(', ')}${n > 4 ? `, and ${n - 4} more` : ''}`;
  if (!p.at) return { text: `${doing} will conflict in ${files}.`, tone: 'warn' };
  return { text: `${doing} will stop at ${short(p.at.sha)} “${p.at.subject}”, commit ${p.at.step} of ${p.total}, with conflicts in ${files}.`, tone: 'warn' };
}
