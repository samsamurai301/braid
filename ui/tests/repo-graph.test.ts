import { describe, expect, it } from 'vitest';
import { graphWidth, LANE, LANE_COLOURS, laneColour, laneX, nodeShape, pushPull, rowPaths } from '../src/lib/repo/graph.ts';
import type { GraphRow, LogCommit } from '../src/lib/repo/types.ts';

function commit(sha: string, parents: string[], over: Partial<LogCommit> = {}): LogCommit {
  return { sha, parents, author: 'A', email: 'a@x', time: 0, subject: sha, refs: [], ai: false, ...over };
}

describe('lanes', () => {
  it('centres lanes and sizes the column', () => {
    expect(laneX(0)).toBe(LANE / 2);
    expect(laneX(2)).toBe(LANE / 2 + 2 * LANE);
    expect(graphWidth(3)).toBe(3 * LANE);
    expect(graphWidth(0)).toBe(LANE);
  });

  it('cycles colours, all of them tokens', () => {
    expect(laneColour(0)).toBe(LANE_COLOURS[0]);
    expect(laneColour(LANE_COLOURS.length)).toBe(LANE_COLOURS[0]);
    expect(laneColour(-1)).toBe(LANE_COLOURS[LANE_COLOURS.length - 1]);
    for (const c of LANE_COLOURS) expect(c).toMatch(/^var\(--[a-z0-9-]+\)$/);
    // Authorship and status colours keep their meaning.
    for (const c of LANE_COLOURS) expect(c).not.toMatch(/--(human|ai|mixed|unknown|ok|warn|crit|accent)\)/);
  });
});

describe('rowPaths', () => {
  const h = 32;
  it('draws a through line straight down its lane', () => {
    const row: GraphRow = { lane: 0, color: 0, lines: [[0, 1, 1, 3]] };
    const [p] = rowPaths(row, h);
    expect(p?.d).toBe(`M ${laneX(1)} 0 V ${h}`);
    expect(p?.colour).toBe(laneColour(3));
  });

  it('draws lines into the node, straight or bent', () => {
    const row: GraphRow = { lane: 0, color: 0, lines: [[1, 0, 0, 0], [1, 2, 0, 1]] };
    const [straight, bent] = rowPaths(row, h);
    expect(straight?.d).toBe(`M ${laneX(0)} 0 V ${h / 2}`);
    expect(bent?.d.startsWith(`M ${laneX(2)} 0 C`)).toBe(true);
    expect(bent?.d.endsWith(`${laneX(0)} ${h / 2}`)).toBe(true);
  });

  it('draws lines out of the node to the parents’ lanes', () => {
    const row: GraphRow = { lane: 1, color: 0, lines: [[2, 1, 1, 0], [2, 1, 3, 2]] };
    const [down, out] = rowPaths(row, h);
    expect(down?.d).toBe(`M ${laneX(1)} ${h / 2} V ${h}`);
    expect(out?.d.startsWith(`M ${laneX(1)} ${h / 2} C`)).toBe(true);
    expect(out?.d.endsWith(`${laneX(3)} ${h}`)).toBe(true);
  });
});

describe('nodeShape', () => {
  it('tells HEAD, merges and stashes apart', () => {
    expect(nodeShape(commit('a', ['b']), 'a')).toBe('head');
    expect(nodeShape(commit('a', ['b', 'c']), null)).toBe('merge');
    expect(nodeShape(commit('a', ['b'], { refs: [{ kind: 'stash', name: 'stash@{0}', current: false }] }), 'a')).toBe('stash');
    expect(nodeShape(commit('a', ['b']), 'z')).toBe('commit');
  });
});

describe('pushPull', () => {
  // o---a---b (HEAD)
  //      \
  //       c (upstream)
  const commits = [commit('b', ['a']), commit('c', ['a']), commit('a', ['o']), commit('o', [])];

  it('marks commits only on HEAD to push and only upstream to pull', () => {
    const { push, pull } = pushPull(commits, 'b', 'c');
    expect([...push]).toEqual(['b']);
    expect([...pull]).toEqual(['c']);
  });

  it('marks nothing when up to date or without an upstream', () => {
    expect(pushPull(commits, 'b', 'b').push.size).toBe(0);
    expect(pushPull(commits, 'b', null).pull.size).toBe(0);
  });
});
