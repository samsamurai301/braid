// The git client's last open rows: collapsing merges, dropping a branch on
// another, and ignore-file templates.
import { describe, expect, it } from 'vitest';
import { collapseKey, collapseParam, isCollapsed, NO_COLLAPSE, parseCollapse, sideCount, toggleCollapse } from '../src/lib/repo/collapse.ts';
import { dropChoices, readDragged } from '../src/lib/repo/drop.ts';
import { filterTemplates, findTemplate, newLines } from '../src/lib/repo/ignore.ts';
import type { IgnoreTemplate } from '../src/lib/repo/types.ts';

const a = 'a'.repeat(40);
const b = 'b'.repeat(40);
const c = 'c'.repeat(40);

describe('collapsing merges', () => {
  it('builds the log parameter', () => {
    expect(collapseParam(NO_COLLAPSE)).toBeNull();
    expect(collapseParam({ all: true, shas: [a] })).toBe('all');
    expect(collapseParam({ all: false, shas: [a, b] })).toBe(`${a},${b}`);
  });

  it('remembers choices per repo and survives bad storage', () => {
    expect(collapseKey('01REPO/')).toBe('braid.collapse.01REPO/');
    expect(parseCollapse(JSON.stringify({ all: false, shas: [a, 'not a sha', 3] }))).toEqual({ all: false, shas: [a] });
    expect(parseCollapse('{')).toEqual(NO_COLLAPSE);
    expect(parseCollapse(null)).toEqual(NO_COLLAPSE);
    const many = Array.from({ length: 400 }, (_, i) => i.toString(16).padStart(40, '0'));
    expect(parseCollapse(JSON.stringify({ all: false, shas: many })).shas).toHaveLength(300);
  });

  it('toggles one merge, and expanding one out of "all" keeps the others', () => {
    let s = toggleCollapse(NO_COLLAPSE, a, [a, b]);
    expect(s).toEqual({ all: false, shas: [a] });
    expect(isCollapsed(s, a)).toBe(true);
    s = toggleCollapse(s, a, [a, b]);
    expect(isCollapsed(s, a)).toBe(false);
    s = toggleCollapse({ all: true, shas: [] }, a, [a, b, c]);
    expect(s).toEqual({ all: false, shas: [b, c] });
  });

  it('counts only what the merge’s side brought in', () => {
    // m merges f2 (side: f2, f1) into b; f1 forks from r, b from r.
    const commits = [
      { sha: 'm', parents: ['b', 'f2'] },
      { sha: 'f2', parents: ['f1'] },
      { sha: 'b', parents: ['r'] },
      { sha: 'f1', parents: ['r'] },
      { sha: 'r', parents: [] },
    ];
    expect(sideCount(commits, 'm')).toBe(2);
    expect(sideCount(commits, 'b')).toBe(0);
    expect(sideCount(commits, 'nope')).toBe(0);
    // A side commit the mainline also reaches isn't hidden.
    const shared = [
      { sha: 'm', parents: ['x', 'y'] },
      { sha: 'x', parents: ['y'] },
      { sha: 'y', parents: [] },
    ];
    expect(sideCount(shared, 'm')).toBe(0);
  });
});

describe('dropping a branch on another', () => {
  const main = { name: 'main', current: true, worktree: null };
  const dev = { name: 'develop', current: false, worktree: null };

  it('offers merge and rebase on the current branch', () => {
    const { choices } = dropChoices({ name: 'feat/x', remote: false }, main);
    expect(choices.map((c) => c.action)).toEqual(['merge', 'rebase']);
    expect(choices[0]?.label).toBe('Merge feat/x into main…');
    expect(choices[1]?.label).toBe('Rebase main onto feat/x…');
  });

  it('checks out first, or fast-forwards, on another branch', () => {
    const { choices } = dropChoices({ name: 'origin/main', remote: true }, dev);
    expect(choices.map((c) => c.action)).toEqual(['checkout-merge', 'checkout-rebase', 'ff']);
    expect(choices[2]?.label).toBe('Fast-forward develop to origin/main');
  });

  it('does nothing on itself, and explains a branch checked out elsewhere', () => {
    expect(dropChoices({ name: 'main', remote: false }, main)).toEqual({ choices: [], reason: null });
    const away = dropChoices({ name: 'feat/x', remote: false }, { ...dev, worktree: '/w/web.worktrees/dev' });
    expect(away.choices).toEqual([]);
    expect(away.reason).toContain('another worktree');
  });

  it('reads only branches back from a drop', () => {
    expect(readDragged(JSON.stringify({ name: 'feat/x', remote: true }))).toEqual({ name: 'feat/x', remote: true });
    expect(readDragged('{"name":""}')).toBeNull();
    expect(readDragged('a file')).toBeNull();
  });
});

describe('ignore templates', () => {
  const list: IgnoreTemplate[] = [
    { id: 'node', name: 'Node', lines: ['# Dependencies', 'node_modules/', 'dist/', '.env', ''] },
    { id: 'macos', name: 'macOS', lines: ['.DS_Store'] },
    { id: 'jetbrains', name: 'JetBrains IDEs', lines: ['.idea/'] },
  ];

  it('filters by name with prefix matches first', () => {
    expect(filterTemplates(list, 'n').map((t) => t.id)).toEqual(['node', 'jetbrains']);
    expect(filterTemplates(list, '').length).toBe(3);
    expect(findTemplate(list, 'MACOS')?.id).toBe('macos');
    expect(findTemplate(list, 'mac')).toBeNull();
  });

  it('previews only the patterns the file lacks', () => {
    expect(newLines(list[0]?.lines ?? [], 'node_modules/\n# dist/\n')).toEqual(['dist/', '.env']);
    expect(newLines(['a', 'a', ' b '], '')).toEqual(['a', 'b']);
    expect(newLines(['x'], 'x\n')).toEqual([]);
  });
});
