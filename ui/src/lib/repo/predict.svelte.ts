// Conflict prediction for the merge, cherry-pick and revert dialogs:
// braidd asks `git merge-tree` without changing anything, and the dialog's
// note says what to expect. It never blocks the action.

import type { Tone } from './dialogs.ts';
import { predictionText } from './prediction.ts';
import { repo } from './store.svelte.ts';

type Op = 'merge' | 'cherry-pick' | 'revert';

class Predictor {
  text = $state('');
  tone = $state<Tone | undefined>(undefined);
  /** What was last asked about; plain, so reading it in a template is safe. */
  private asked = '';
  private timer: ReturnType<typeof setTimeout> | null = null;
  private seq = 0;

  /** The note's text for `rev`. Asks braidd (after a pause, outside the
   * render) when `rev` changed. */
  note(op: Op, rev: string, into: string): string {
    const key = `${op}\u0001${rev.trim()}\u0001${into}`;
    if (key !== this.asked) {
      this.asked = key;
      if (this.timer) clearTimeout(this.timer);
      this.timer = setTimeout(() => void this.fetch(op, rev.trim(), into), 250);
    }
    return this.text;
  }

  reset(): void {
    this.asked = '';
    this.text = '';
    this.tone = undefined;
  }

  private async fetch(op: Op, rev: string, into: string): Promise<void> {
    const mine = ++this.seq;
    const a = repo.api;
    this.text = '';
    this.tone = undefined;
    if (!a || !rev) return;
    this.text = 'Checking for conflicts…';
    try {
      const p = await a.predict(op, rev);
      if (mine !== this.seq) return;
      const r = predictionText(op, rev, into, p);
      this.text = r.text;
      this.tone = r.tone;
    } catch {
      // An older braidd, or a revision it can't read: say nothing.
      if (mine === this.seq) this.text = '';
    }
  }
}

export const predictor = new Predictor();
