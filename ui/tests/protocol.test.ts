import { readFileSync } from 'node:fs';
import { decode } from '@msgpack/msgpack';
import { describe, expect, it } from 'vitest';
import { Graph } from '../src/lib/graph.ts';
import { heatWords, overlapSentence } from '../src/lib/observe.ts';
import type { MapNode, ServerMsg } from '../src/lib/types.ts';

const fixture = new URL('../../crates/braid-stream/tests/fixtures/snapshot.msgpack', import.meta.url);
const sessionsFixture = new URL('../../crates/braid-stream/tests/fixtures/sessions.msgpack', import.meta.url);
const worktreesFixture = new URL('../../crates/braid-stream/tests/fixtures/worktrees.msgpack', import.meta.url);

function node(id: string, kind: MapNode['kind'], parent: string | null, name: string, changes = 0): MapNode {
  return { id, kind, parent, name, path: name, lines: 10, files: kind === 'file' ? 1 : 0, changes, binary: false, kids: 0, rect: [0, 0, 10, 10], ai: 0, mixed: 0, human: 0 };
}

describe('the stream protocol', () => {
  it('decodes the snapshot braid-stream encodes', () => {
    const msg = decode(readFileSync(fixture)) as ServerMsg;
    expect(msg.t).toBe('snapshot');
    if (msg.t !== 'snapshot') return;
    expect(msg.version).toBe(3);
    expect(msg.world).toEqual([1600, 1000]);
    const file = msg.nodes.find((n) => n.kind === 'file');
    expect(file).toMatchObject({ id: 'F', parent: 'R', name: 'useCart.ts', lines: 120, changes: 14, kids: 0, ai: 40, mixed: 4, human: 0 });
    expect(file?.rect).toEqual([20, 40, 100, 50]);
    expect(msg.nodes.find((n) => n.kind === 'workspace')?.parent).toBeNull();

    const g = new Graph();
    g.apply(msg);
    expect(g.groupHidden()).toBe(true);
    expect(g.depth('R')).toBe(1);
    expect(g.depth('F')).toBe(2);
    expect(g.displayPath('F')).toBe('web/src/useCart.ts');
  });
});

describe('the sessions frame', () => {
  it('decodes the fleet braid-stream encodes, and leaves the map alone', () => {
    const msg = decode(readFileSync(sessionsFixture)) as ServerMsg;
    expect(msg.t).toBe('sessions');
    if (msg.t !== 'sessions') return;
    const [cc, cx] = msg.sessions;
    expect(cc).toMatchObject({
      name: 'Claude Code',
      monogram: 'CC',
      state: 'waiting',
      reason: 'permission',
      summary: 'Wants to run npm test',
      inbox: true,
      worktree: 'cart',
      target: ['W', 'G', 'R', 'F'],
      focusable: true,
    });
    expect(cx).toMatchObject({ agent: 'codex', state: 'working', model: null, reason: null, inbox: false });
    const g = new Graph();
    expect(g.apply(msg)).toBe('ok');
    expect(g.nodes.size).toBe(0);
  });
});

describe('the worktrees frame', () => {
  it('decodes the worktrees braid-stream encodes, and leaves the map alone', () => {
    const msg = decode(readFileSync(worktreesFixture)) as ServerMsg;
    expect(msg.t).toBe('worktrees');
    if (msg.t !== 'worktrees') return;
    expect(msg.ws).toBe('01J0WS');
    const [cart, probe] = msg.worktrees;
    expect(cart).toEqual({
      id: '01JWORKTREE1',
      repo: 'R',
      repo_name: 'web',
      name: 'cart',
      path: '/home/dev/acme/web.worktrees/cart',
      branch: 'braid/cart',
      base: 'main',
      parked: false,
      missing: false,
      locked: false,
      braid: true,
      setup: 'failed',
      setup_code: 1,
      setup_log: '/home/dev/.braid/logs/setup/web/cart.log',
      changed: 3,
      ahead: 2,
      behind: 0,
      created: 1_793_900_000,
    });
    expect(probe).toMatchObject({ name: 'probe', braid: false, parked: true, base: null, setup: null, ahead: null });
    const g = new Graph();
    expect(g.apply(msg)).toBe('ok');
    expect(g.nodes.size).toBe(0);
  });
});

describe('the frames agents’ work arrives in', () => {
  const read = (name: string) =>
    decode(readFileSync(new URL(`../../crates/braid-stream/tests/fixtures/${name}.msgpack`, import.meta.url))) as ServerMsg;

  it('decodes usage, and keeps none apart from zero', () => {
    const msg = read('sessions');
    if (msg.t !== 'sessions') throw new Error(msg.t);
    expect(msg.sessions[0]).toMatchObject({
      usage: { input: 1200, output: 34_500, cache_read: 2_400_000, cache_write: 81_000, requests: 41, cost: 1_880_000, unpriced: 2 },
      overlaps: 1,
    });
    expect(msg.sessions[1]?.usage).toBeNull();
  });

  it('decodes overlaps into the sentence the inbox shows', () => {
    const msg = read('overlaps');
    if (msg.t !== 'overlaps') throw new Error(msg.t);
    const [o] = msg.overlaps;
    if (!o) throw new Error('no overlap');
    const names = [{ id: '01JSESSION1', name: 'Claude Code' }, { id: '01JSESSION2', name: 'Codex' }];
    expect(overlapSentence(o, names)).toBe('Conflict: Claude Code (cart) and Codex (checkout) both change src/useCart.ts');
    expect(o.files[0]).toMatchObject({ target: ['W', 'G', 'R', 'F'], a: [[40, 58]], b: [[41, 44], [57, 57]] });
    expect(new Graph().apply(msg)).toBe('ok');
  });

  it('decodes heat, and leaves the map alone', () => {
    const msg = read('heat');
    if (msg.t !== 'heat') throw new Error(msg.t);
    expect(msg.all).toBe(true);
    const h = msg.nodes[0];
    expect(heatWords(h, (h?.at ?? 0) + 60_000)).toBe('Claude Code 1 min ago · +12 −3');
    const g = new Graph();
    expect(g.apply(msg)).toBe('ok');
    expect(g.nodes.size).toBe(0);
  });
});

describe('Graph', () => {
  const snapshot = (): ServerMsg => ({
    t: 'snapshot',
    ws: 'W',
    version: 1,
    root: 'W',
    world: [1600, 1000],
    nodes: [node('W', 'workspace', null, 'ws'), node('R', 'repo', 'W', 'web'), node('a', 'file', 'R', 'a.ts')],
  });

  it('applies diffs in order and reports gaps', () => {
    const g = new Graph();
    g.apply(snapshot());
    expect(g.apply({ t: 'diff', ws: 'W', from: 1, to: 2, upserts: [node('b', 'file', 'R', 'B.ts', 5)], removes: [] })).toBe('ok');
    expect(g.kids('R').map((n) => n.name)).toEqual(['a.ts', 'B.ts']);
    expect(g.apply({ t: 'diff', ws: 'W', from: 5, to: 6, upserts: [], removes: ['a'] })).toBe('gap');
    expect(g.nodes.has('a')).toBe(true);
  });

  it('removes a container with everything inside it', () => {
    const g = new Graph();
    g.apply(snapshot());
    g.apply({ t: 'nodes', ws: 'W', version: 1, nodes: [node('d', 'folder', 'R', 'src'), node('x', 'file', 'd', 'x.ts')] });
    g.opened.add('d');
    g.apply({ t: 'diff', ws: 'W', from: 1, to: 2, upserts: [], removes: ['d'] });
    expect(g.nodes.has('x')).toBe(false);
    expect(g.opened.has('d')).toBe(false);
    expect(g.kids('R').map((n) => n.id)).toEqual(['a']);
  });

  it('moves a node to its new parent', () => {
    const g = new Graph();
    g.apply(snapshot());
    g.apply({ t: 'nodes', ws: 'W', version: 1, nodes: [node('d', 'folder', 'R', 'lib')] });
    g.apply({ t: 'diff', ws: 'W', from: 1, to: 2, upserts: [node('a', 'file', 'd', 'a.ts')], removes: [] });
    expect(g.kids('R').map((n) => n.id)).toEqual(['d']);
    expect(g.kids('d').map((n) => n.id)).toEqual(['a']);
    expect(g.lineage('a').map((n) => n.id)).toEqual(['W', 'R', 'd', 'a']);
  });
});
