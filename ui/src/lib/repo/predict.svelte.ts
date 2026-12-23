// Conflict prediction for the merge, rebase, cherry-pick and revert
// dialogs: braidd asks `git merge-tree` without changing anything, and the
// dialog's note says what to expect. It never blocks the action.

import type { Tone } from './dialogs.ts';
import { predictionText } from './prediction.ts';
import { repo } from './store.svelte.ts';
import type { PredictAsk } from './types.ts';

class Predictor {
  text = $state('');
  tone = $state<Tone | undefined>(undefined);
  /** What was last asked about; plain, so reading it in a template is safe. */
  private asked = '';
  private timer: ReturnType<typeof setTimeout> | null = null;
  private seq = 0;

  /** The note's text for `ask`, null for nothing to foresee. Asks braidd
   * (after a pause, outside the render) when the question changed. `what`
   * and `into` name the two sides in the answer. */
  note(ask: PredictAsk | null, what: string | null, into: string): string {
    const key = JSON.stringify([ask, into]);
    if (key !== this.asked) {
      this.asked = key;
      if (this.timer) clearTimeout(this.timer);
      this.timer = setTimeout(() => void this.fetch(ask, what, into), 250);
    }
    return this.text;
  }

  reset(): void {
    this.asked = '';
    this.text = '';
    this.tone = undefined;
  }

  private async fetch(ask: PredictAsk | null, what: string | null, into: string): Promise<void> {
    const mine = ++this.seq;
    const a = repo.api;
    this.text = '';
    this.tone = undefined;
    if (!a || !ask) return;
    this.text = 'Checking for conflicts…';
    try {
      const p = await a.predict(ask);
      if (mine !== this.seq) return;
      const r = predictionText(ask.op, what, into, p);
      this.text = r.text;
      this.tone = r.tone;
    } catch {
      // An older braidd, or a revision it can't read: say nothing.
      if (mine === this.seq) this.text = '';
    }
  }
}

export const predictor = new Predictor();
