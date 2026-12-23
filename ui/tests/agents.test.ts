import { describe, expect, it } from 'vitest';
import { accessibleName, context, inboxOrder, markerClass, markerHost, modelName, needs, stateLabel, title } from '../src/lib/agents.ts';
import { Graph } from '../src/lib/graph.ts';
import type { MapNode, Session } from '../src/lib/types.ts';

function session(over: Partial<Session> = {}): Session {
  return {
    id: 's1', agent: 'claude-code', name: 'Claude Code', monogram: 'CC', model: 'claude-opus-5', state: 'working',
    reason: null, summary: null, guessed: false, seen: false, inbox: false, repo: 'R', repo_name: 'web',
    branch: 'main', worktree: null, cwd: '/home/dev/acme/web', target: ['W', 'R', 'D', 'F'], file: 'src/a.ts',
    files: ['src/a.ts'], edited: 1, added: 3, removed: 1, started: 1, since: 1, last: 1, focusable: true, usage: null, overlaps: 0, ...over,
  };
}

describe('agent copy', () => {
  it('says a model as people do, and leaves IDs it doesn’t know alone', () => {
    expect(['claude-opus-5-6', 'claude-sonnet-5', 'claude-haiku-4-5-20251001', 'gpt-5.6-sol', 'claude-3-5-sonnet-20241022'].map(modelName)).toEqual([
      'Opus 5.6', 'Sonnet 5', 'Haiku 4.5', 'gpt-5.6-sol', 'claude-3-5-sonnet-20241022',
    ]);
    expect(title(session())).toBe('Claude Code · Opus 5');
    expect(title(session({ model: null }))).toBe('Claude Code');
    expect(context(session(), false)).toBe('web · main');
  });

  it('names markers and says what is needed in plain words', () => {
    const asking = session({ state: 'waiting', reason: 'permission', summary: 'Wants to run npm test', inbox: true });
    expect(accessibleName(asking)).toBe('Claude Code in web, waiting for permission');
    expect(needs(asking)).toBe('Wants to run npm test');
    expect(stateLabel(asking)).toBe('Needs you');
    expect(markerClass(asking)).toBe('bd-agent bd-agent--waiting');
    const done = session({ state: 'ready', inbox: true, worktree: 'cart' });
    expect(needs(done)).toBe('Finished its turn');
    expect(accessibleName(done)).toBe('Claude Code in cart, finished its turn');
    expect(markerClass(done)).toBe('bd-agent bd-agent--done');
    expect(context(done)).toBe('web · worktree cart · src/a.ts');
    expect(markerClass(session())).toBe('bd-agent');
    expect(stateLabel(session({ state: 'ended', guessed: true }))).toBe('Gone quiet');
  });

  it('orders the inbox newest first and leaves out what needs nobody', () => {
    const list = [
      session({ id: 'a', inbox: true, since: 5 }),
      session({ id: 'b', inbox: false, since: 9 }),
      session({ id: 'c', inbox: true, since: 7 }),
    ];
    expect(inboxOrder(list).map((s) => s.id)).toEqual(['c', 'a']);
  });
});

describe('markers', () => {
  const node = (id: string, kind: MapNode['kind'], parent: string | null, w: number): MapNode => ({
    id, kind, parent, name: id, path: id, lines: 1, files: 1, changes: 0, binary: false, kids: 1,
    rect: [0, 0, w, w], ai: 0, mixed: 0, human: 0,
  });
  const graph = () => {
    const g = new Graph();
    g.apply({
      t: 'snapshot', ws: 'W', version: 1, root: 'W', world: [1600, 1000],
      nodes: [node('W', 'workspace', null, 1600), node('R', 'repo', 'W', 400), node('D', 'folder', 'R', 100), node('F', 'file', 'D', 10)],
    });
    return g;
  };

  it('sit on the file when it is big enough, else on the nearest region that is', () => {
    const g = graph();
    expect(markerHost(g, session(), (id) => (g.get(id)?.rect[2] ?? 0) * 1)).toBe('D');
    expect(markerHost(g, session(), (id) => (g.get(id)?.rect[2] ?? 0) * 4)).toBe('F');
    expect(markerHost(g, session(), (id) => (g.get(id)?.rect[2] ?? 0) * 0.01)).toBe('R');
  });

  it('use what is loaded when the file is not', () => {
    const g = graph();
    expect(markerHost(g, session({ target: ['W', 'R', 'D', 'X'] }), () => 1000)).toBe('D');
    expect(markerHost(g, session({ target: ['W'] }), () => 1000)).toBeNull();
  });
});
