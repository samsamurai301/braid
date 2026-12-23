// Every repo's branch and uncommitted changes, for the repo tabs. braidd
// says when a repo changed; that repo alone is read again, once per burst.

import { repoBriefs } from './api.ts';
import type { RepoBrief } from './types.ts';

const WAIT = 200;

export class Tabs {
  briefs = $state.raw<Record<string, RepoBrief>>({});
  private ws: string | null = null;
  private readonly waiting = new Map<string, ReturnType<typeof setTimeout>>();

  constructor(private readonly read: typeof repoBriefs = repoBriefs) {}

  /** Reads every repo of the workspace. */
  async load(ws: string): Promise<void> {
    if (ws !== this.ws) {
      this.stop();
      this.briefs = {};
      this.ws = ws;
    }
    await this.fetch(ws, null);
  }

  /** Something in this repo changed. */
  touch(repo: string): void {
    const ws = this.ws;
    if (!ws || this.waiting.has(repo)) return;
    this.waiting.set(
      repo,
      setTimeout(() => {
        this.waiting.delete(repo);
        void this.fetch(ws, repo);
      }, WAIT),
    );
  }

  stop(): void {
    for (const t of this.waiting.values()) clearTimeout(t);
    this.waiting.clear();
    this.ws = null;
  }

  private async fetch(ws: string, repo: string | null): Promise<void> {
    try {
      const r = await this.read(ws, repo);
      if (this.ws !== ws) return;
      const next = repo ? { ...this.briefs } : {};
      for (const b of r.repos) next[b.id] = b;
      this.briefs = next;
    } catch {
      // The tabs keep what they last knew; the next change reads again.
    }
  }
}
