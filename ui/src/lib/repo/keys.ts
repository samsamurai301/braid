// Keyboard helpers: two-key sequences (`g r`), whether a key press belongs
// to a text field, and the Repository view's single-key actions.

export function typing(t: EventTarget | null): boolean {
  return (
    t instanceof HTMLElement &&
    (t.isContentEditable || t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT') &&
    // A field left focused inside a dialog that has closed isn't being typed in.
    !t.closest('dialog:not([open])')
  );
}

/** Two keys in a row within `window` ms, like `g r`. */
export class Sequence {
  private first: string | null = null;
  private at = 0;

  constructor(
    private readonly leaders: string[] = ['g'],
    private readonly window = 1200,
  ) {}

  /** Feeds a key. Returns the sequence when one completes, `'pending'`
   * when this key started one, or null. */
  feed(key: string, now = Date.now()): string | 'pending' | null {
    const k = key.length === 1 ? key.toLowerCase() : key;
    if (this.first && now - this.at <= this.window) {
      const seq = `${this.first} ${k}`;
      this.first = null;
      return seq;
    }
    this.first = null;
    if (this.leaders.includes(k)) {
      this.first = k;
      this.at = now;
      return 'pending';
    }
    return null;
  }

  /** A leader was pressed and the next key, within the window, completes
   * the sequence: other key handlers should leave that key alone. */
  waiting(now = Date.now()): boolean {
    return this.first !== null && now - this.at <= this.window;
  }

  reset(): void {
    this.first = null;
  }
}

/** The Repository view's keys, outside text fields (docs/plan/06-git-client.md). */
export type RepoKey =
  | 'stage'
  | 'unstage'
  | 'discard'
  | 'message'
  | 'branch'
  | 'tag'
  | 'merge'
  | 'rebase'
  | 'fetch'
  | 'pull'
  | 'push'
  | 'next-hunk'
  | 'prev-hunk'
  | 'search'
  | 'undo';

export function repoKey(e: Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>): RepoKey | null {
  if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === 'z' && !e.shiftKey) return 'undo';
  if (e.metaKey || e.ctrlKey || e.altKey) return null;
  switch (e.key) {
    case 's':
      return 'stage';
    case 'u':
      return 'unstage';
    case 'x':
      return 'discard';
    case 'c':
      return 'message';
    case 'b':
      return 'branch';
    case 't':
      return 'tag';
    case 'm':
      return 'merge';
    case 'r':
      return 'rebase';
    case 'f':
      return 'fetch';
    case 'l':
      return 'pull';
    case 'p':
      return 'push';
    case 'n':
      return 'next-hunk';
    case 'N':
      return 'prev-hunk';
    case '/':
      return 'search';
    default:
      return null;
  }
}

/** Where a list's cursor goes for a navigation key, or null for others. */
export function listMove(key: string, i: number, n: number, page = 10): number | null {
  if (n <= 0) return null;
  switch (key) {
    case 'ArrowDown':
    case 'j':
      return Math.min(n - 1, i + 1);
    case 'ArrowUp':
    case 'k':
      return Math.max(0, i - 1);
    case 'Home':
      return 0;
    case 'End':
      return n - 1;
    case 'PageDown':
      return Math.min(n - 1, i + page);
    case 'PageUp':
      return Math.max(0, i - page);
    default:
      return null;
  }
}
