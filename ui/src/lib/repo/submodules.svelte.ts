// What a push would leave other people without: the submodules whose
// commits aren't on their own remotes yet. The push dialogs show it as a
// note; it never stops the push.

import { repo } from './store.svelte.ts';
import { plural } from './text.ts';
import type { NotPushed } from './types.ts';

export function notPushedText(list: NotPushed[]): string {
  const first = list[0];
  if (!first) return '';
  if (list.length === 1) return `${first.path} has ${plural(first.commits, 'commit')} that ${first.commits === 1 ? 'isn’t' : 'aren’t'} on its own remote. Push ${first.path} first: without that, nobody else can check out what you push here.`;
  return `These submodules have commits that aren’t on their own remotes: ${list.map((s) => `${s.path} (${s.commits})`).join(', ')}. Push them first: without that, nobody else can check out what you push here.`;
}

class PushCheck {
  text = $state('');
  /** What was last asked about; plain, so reading it in a template is safe. */
  private asked = '';

  reset(): void {
    this.asked = '';
    this.text = '';
  }

  /** The note for pushing these branches, each to its remote. Asks braidd,
   * outside the render, when that changed. */
  note(places: { branch: string; remote: string }[]): string {
    const key = JSON.stringify(places.map((p) => [p.remote, p.branch]));
    if (key !== this.asked) {
      this.asked = key;
      queueMicrotask(() => void this.fetch(key, places));
    }
    return this.text;
  }

  private async fetch(key: string, places: { branch: string; remote: string }[]): Promise<void> {
    if (key !== this.asked) return;
    this.text = '';
    const at = repo.api;
    if (!at || !repo.refs?.submodules.length) return;
    try {
      const found = new Map<string, NotPushed>();
      for (const remote of new Set(places.map((p) => p.remote))) {
        const branches = places.filter((p) => p.remote === remote).map((p) => p.branch);
        for (const s of (await at.submodulesNotPushed(remote, branches)).submodules) {
          const known = found.get(s.path);
          if (!known || known.commits < s.commits) found.set(s.path, s);
        }
      }
      if (key === this.asked) this.text = notPushedText([...found.values()]);
    } catch {
      // A remote or a branch that's gone: the push itself says so.
    }
  }
}

export const pushCheck = new PushCheck();
