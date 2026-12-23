import { describe, expect, it } from 'vitest';
import { render } from 'svelte/server';
import Ribbon from '../src/lib/repo/components/CommitAuthorship.svelte';
import { sharePercent, shareWords } from '../src/lib/repo/text.ts';
import type { CommitAuthorship } from '../src/lib/repo/types.ts';

const of = (over: Partial<CommitAuthorship>): CommitAuthorship => ({
  ai: 0, mixed: 0, human: 0, unknown: 0, agents: [], people: [], sessions: 0, grade: null, ...over,
});

describe('who wrote a commit', () => {
  it('is a sentence that keeps unknown apart from people', () => {
    expect(shareWords(of({ ai: 120, mixed: 8, human: 4, unknown: 62, agents: ['Claude Code'], people: ['Ana Lima'], grade: 'A' }))).toBe(
      '62% of the added lines (120 of 194) by Claude Code; 8 lines by an agent, then changed by a person; 4 lines by Ana Lima; no evidence for 62 lines.',
    );
    expect(shareWords(of({ unknown: 1 }))).toBe('Unknown: no evidence for 1 line this commit adds.');
    expect(shareWords(of({ mixed: 2, agents: ['Codex'], grade: 'A' }))).toBe('2 lines by Codex, then changed by a person.');
    expect(shareWords(of({ ai: 3, agents: ['Codex'], grade: 'A' }), true)).toBe('3 lines by Codex in the merge itself. The commits it brings in say who wrote theirs.');
  });

  it('never rounds to all or to none', () => {
    expect([sharePercent(999, 1000), sharePercent(1, 1000), sharePercent(3, 3), sharePercent(0, 5)]).toEqual(['over 99%', 'under 1%', '100%', '0%']);
  });

  it('is a ribbon in colour and pattern, with its evidence grade', () => {
    const { body } = render(Ribbon, { props: { of: of({ ai: 3, unknown: 1, agents: ['Codex'], grade: 'C' }) } });
    expect(body).toContain('aria-label="Agent: 3 lines; Unknown: 1 line"');
    expect(body).toMatch(/bd-auth--ai[^>]*flex: 3[^]*bd-auth--unknown[^>]*flex: 1/);
    expect(body).not.toContain('bd-auth--human');
    expect(body).toContain('bd-grade--c');
    expect(body).toContain('Evidence grade C: imported from another tool');
  });
});
