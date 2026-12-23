// Ignoring: patterns made from a path, and what a pattern matches while
// it's being typed.

import { failure } from './api.ts';
import type { Tone } from './dialogs.ts';
import { repo } from './store.svelte.ts';
import { plural } from './text.ts';
import type { IgnoreMatch } from './types.ts';

/** A path as a pattern for itself: `[`, `*`, `?`, a backslash and a space
 * at the end mean something else in an ignore file. */
export const literal = (path: string): string => path.replace(/[\\*?[\]]/g, '\\$&').replace(/ $/, '\\ ');

/** Patterns to start from: the file, its kind, the folders it's in. */
export function suggestions(path: string): { value: string; label: string }[] {
  const slash = path.lastIndexOf('/');
  const dot = path.lastIndexOf('.');
  const out = [{ value: `/${literal(path)}`, label: 'This file' }];
  if (dot > slash + 1 && dot < path.length - 1) {
    const ext = `*${literal(path.slice(dot))}`;
    out.push({ value: ext, label: `Every ${path.slice(dot)} file` });
  }
  const parts = path.split('/').slice(0, -1);
  if (parts.length) out.push({ value: `/${literal(parts.join('/'))}/`, label: `The folder ${parts.join('/')}` });
  return out;
}

/** Why a pattern can't be used, or null. */
export function badPattern(p: string): string | null {
  const t = p.trim();
  if (!t || t === '!') return 'Type a pattern.';
  return t.startsWith('#') ? 'A line that starts with # is a comment. Write \\# for a name that starts with #.' : null;
}

export function matchWords(pattern: string, m: IgnoreMatch): { text: string; tone: Tone | undefined } {
  const again = pattern.trim().startsWith('!');
  const tracked = m.tracked
    ? ` ${plural(m.tracked, 'file')} git tracks already ${m.tracked === 1 ? 'matches' : 'match'} too, and ${m.tracked === 1 ? 'stays' : 'stay'} tracked.`
    : '';
  if (!m.count) return { text: `${again ? 'It brings no file back.' : 'It matches no new file now.'}${tracked}`, tone: 'warn' };
  return { text: `${again ? 'It shows' : 'It hides'} ${plural(m.count, 'new file')}${again ? ' again' : ''}.${tracked}`, tone: m.tracked ? 'warn' : 'ok' };
}

class Matcher {
  text = $state('');
  tone = $state<Tone | undefined>(undefined);
  files = $state('');
  private asked = '';
  private timer: ReturnType<typeof setTimeout> | null = null;
  private seq = 0;

  /** The note for `pattern`. Asks braidd, after a pause and outside the
   * render, when it changed. */
  note(pattern: string): string {
    if (pattern !== this.asked) {
      this.asked = pattern;
      if (this.timer) clearTimeout(this.timer);
      this.timer = setTimeout(() => void this.fetch(pattern), 200);
    }
    return this.text;
  }

  reset(): void {
    this.seq++;
    this.asked = this.text = this.files = '';
    this.tone = undefined;
  }

  async fetch(pattern: string): Promise<void> {
    const mine = ++this.seq;
    const api = repo.api;
    if (!api || badPattern(pattern)) {
      this.text = this.files = '';
      this.tone = undefined;
      return;
    }
    try {
      const m = await api.ignoreMatch(pattern);
      if (mine !== this.seq) return;
      const w = matchWords(pattern, m);
      this.text = w.text;
      this.tone = w.tone;
      this.files = [...m.files, ...(m.count > m.files.length ? [`and ${m.count - m.files.length} more`] : [])].join('\n');
    } catch (e) {
      if (mine !== this.seq) return;
      this.text = failure(e).message;
      this.tone = 'crit';
      this.files = '';
    }
  }
}

export const matcher = new Matcher();
