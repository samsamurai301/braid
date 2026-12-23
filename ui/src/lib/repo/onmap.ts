// From the Repository view to the map: a commit, a branch, a stash or a
// comparison in the Changes lens.

import { tick } from 'svelte';
import { app } from '../app.svelte.ts';
import { loadMapped, type MapRequest } from '../map/mapped.ts';
import { failure } from './api.ts';
import { repo } from './store.svelte.ts';

let asked = 0;

export async function showOnMap(of: MapRequest['of'], name: string, detail: string): Promise<void> {
  const at = repo.api;
  if (!at) return;
  const mine = ++asked;
  let m;
  try {
    m = await loadMapped({ ws: at.ws, repo: at.repo, wt: at.wt, of, name, detail });
  } catch (e) {
    if (mine === asked) repo.problem = failure(e);
    return;
  }
  // Only what was asked for last, and only while it's still on screen.
  if (mine !== asked || repo.api !== at || app.view !== 'repo') return;
  if (!m.files) {
    repo.say(m.against ? `${name} has no change that isn’t in ${m.against} already.` : 'There’s nothing to show: no file changes there.');
    return;
  }
  app.showChange(m);
  // The view that had focus is gone: the map takes it.
  await tick();
  document.querySelector<HTMLElement>('.map')?.focus({ preventScroll: true });
}
