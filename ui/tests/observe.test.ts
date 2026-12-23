import { describe, expect, it } from 'vitest';
import { Graph } from '../src/lib/graph.ts';
import {
  against,
  plusMinus,
  chipWords,
  dayStarts,
  digest,
  heatStep,
  heatWords,
  lineWords,
  loud,
  meetWords,
  mergeTurns,
  money,
  nextFade,
  niceMax,
  overlapRegions,
  overlapSentence,
  overlapsOf,
  since,
  spent,
  spentInFull,
  split,
  stepWords,
  sum,
  tokens,
  took,
  worstFirst,
  type Step,
  type Turn,
  type UsageDay,
} from '../src/lib/observe.ts';
import { buildScene } from '../src/lib/map/scene.ts';
import type { Palette, RGBA } from '../src/lib/map/palette.ts';
import { Ring, STRIDE } from '../src/lib/map/renderer.ts';
import type { MapNode, Overlap, Usage } from '../src/lib/types.ts';

const use = (over: Partial<Usage> = {}): Usage => ({
  input: 0, output: 0, cache_read: 0, cache_write: 0, requests: 1, cost: null, unpriced: 0, ...over,
});

const MIN = 60_000;
const NOW = 1_800_000_000_000;

describe('numbers', () => {
  it('writes money and tokens so nothing used ever reads as nothing', () => {
    expect(money(0)).toBe('$0.00');
    expect(money(1)).toBe('under $0.01');
    expect(money(4_999)).toBe('under $0.01');
    expect(money(5_000)).toBe('$0.01');
    expect(money(1_880_000)).toBe('$1.88');
    expect(money(1_204_400_000)).toBe('$1,204');
    expect(tokens(9_120)).toBe('9,120');
    expect(tokens(12_900)).toBe('12.9K');
    expect(tokens(1_240_000)).toBe('1.2M');
  });

  it('never shows a missing price as free', () => {
    expect(spent(use({ cost: 1_880_000 }))).toBe('est. $1.88');
    expect(spent(use({ output: 34_500 }))).toBe('34.5K tokens written');
    expect(spentInFull(use({ output: 1 }))).toContain('no price known');
    expect(spentInFull(use({ output: 1 }))).not.toContain('$');
    expect(spentInFull(use({ cost: 10_000, unpriced: 2 }))).toContain('2 responses left out: no price known');
  });

  it('adds usages up, and keeps an unknown cost unknown until one has a price', () => {
    expect(sum([]).cost).toBeNull();
    expect(sum([use(), use({ unpriced: 1 })])).toMatchObject({ cost: null, unpriced: 1, requests: 2 });
    expect(sum([use(), use({ cost: 5 }), use({ cost: 0 })]).cost).toBe(5);
  });

  it('says how long things took', () => {
    expect(took(0)).toBe('0.1 s');
    expect(took(420)).toBe('0.4 s');
    expect(took(999)).toBe('1 s');
    expect(took(12_000)).toBe('12 s');
    expect(took(250_000)).toBe('4 min 10 s');
    expect(took(240_000)).toBe('4 min');
    expect(took(7_500_000)).toBe('2 h 5 min');
    expect(since(NOW - 20_000, NOW)).toBe('just now');
    expect(since(NOW - 4 * MIN, NOW)).toBe('4 min ago');
    expect(since(NOW - 125 * MIN, NOW)).toBe('2 h ago');
  });

  it('rounds an axis up to a number people read', () => {
    expect([0, 1, 1.2, 2.4, 3, 7, 12_340_000].map(niceMax)).toEqual([1, 1, 2, 2.5, 5, 10, 20_000_000]);
  });
});

describe('the Agents lens', () => {
  it('goes from darkest to nothing over a day, on the same edges everywhere', () => {
    const age = (min: number) => heatStep(NOW - min * MIN, NOW);
    expect([0, 5, 5.1, 30, 31, 120, 121, 480, 481, 1440, 1441].map(age)).toEqual([5, 5, 4, 4, 3, 3, 2, 2, 1, 1, 0]);
    // A clock a little ahead of ours is still "now".
    expect(age(-1)).toBe(5);
  });

  it('wakes up when the next colour changes, not before and not never', () => {
    expect(nextFade([], NOW)).toBeNull();
    expect(nextFade([NOW - 2000 * MIN], NOW)).toBeNull();
    const wait = nextFade([NOW - 10 * MIN, NOW - 4 * MIN], NOW) as number;
    expect(wait).toBe(MIN + 1);
    expect(heatStep(NOW - 4 * MIN, NOW + wait)).toBe(4);
  });

  it('says in words what the colour says', () => {
    const h = {
      id: 'F', at: NOW - 4 * MIN, added: 38, removed: 6, sessions: 6,
      by: [
        { session: '1', name: 'Claude Code', place: 'web', at: NOW - 4 * MIN },
        { session: '2', name: 'Codex', place: 'toast', at: NOW - 130 * MIN },
      ],
    };
    expect(heatWords(h, NOW)).toBe('Claude Code 4 min ago, Codex 2 h ago, 4 more · +38 −6');
    expect(heatWords(undefined, NOW)).toBe('No agent wrote here in 24 h');
    expect(heatWords({ ...h, at: NOW - 1500 * MIN }, NOW)).toBe('No agent wrote here in 24 h');
  });
});

const side = (name: string, ...sessions: string[]) => ({ checkout: `/${name}`, name, branch: null, main: false, sessions });
const overlap = (over: Partial<Overlap> = {}): Overlap => ({
  id: 'o1', repo: 'R', repo_name: 'web', level: 'conflict', a: side('cart', 'S1'), b: side('checkout', 'S2'),
  files: [{ path: 'src/useCart.ts', level: 'conflict', target: ['W', 'R', 'D', 'F'], a: [[40, 58]], b: [[40, 58]] }],
  count: 1, since: 1, dismissed: false, ...over,
});
const people = [{ id: 'S1', name: 'Claude Code' }, { id: 'S2', name: 'Codex' }];

describe('overlaps', () => {
  it('says who, which file and which lines in one sentence', () => {
    expect(overlapSentence(overlap(), people)).toBe(
      'Conflict: Claude Code (cart) and Codex (checkout) both change src/useCart.ts, lines 40–58',
    );
    expect(overlapSentence(overlap({ count: 3 }), people)).toBe(
      'Conflict: Claude Code (cart) and Codex (checkout) both change src/useCart.ts, lines 40–58, and 2 more files',
    );
  });

  it('never says who when no agent is known to have written it', () => {
    const o = overlap({ a: side('web'), b: side('cart', 'S1', 'S9') });
    expect(overlapSentence(o, people)).toBe(
      'Conflict: Changes in web and Claude Code (cart) both change src/useCart.ts, lines 40–58',
    );
    expect(against(o, 'S1', people)).toBe('changes in web');
  });

  it('names both agents when they share a folder', () => {
    const o = overlap({ level: 'folder', a: side('web', 'S1'), b: side('web', 'S2') });
    expect(overlapSentence(o, people)).toBe('Same folder: Claude Code and Codex both edit src/useCart.ts, lines 40–58');
    expect(against(o, 'S2', people)).toBe('Claude Code');
  });

  it('tells two sessions of the same agent apart', () => {
    const o = overlap({ level: 'folder', a: side('web', 'S1'), b: side('web', 'S2') });
    const at = (h: number) => new Date(2026, 11, 22, h, 5).getTime();
    const twins = (m1: string, m2: string) => [
      { id: 'S1', name: 'Claude Code', model: m1, started: at(9) },
      { id: 'S2', name: 'Claude Code', model: m2, started: at(14) },
    ];
    expect(overlapSentence(o, twins('claude-opus-5-6', 'claude-sonnet-5-6'))).toContain(
      'Claude Code (Opus 5.6) and Claude Code (Sonnet 5.6) both edit',
    );
    expect(against(o, 'S1', twins('claude-opus-5-6', 'claude-opus-5-6'))).toBe('Claude Code (since 14:05)');
  });

  it('leaves out a side that is nothing', () => {
    expect([plusMinus(1200, 14), plusMinus(2, 0), plusMinus(0, 3), plusMinus(0, 0)]).toEqual(['+1,200 −14', '+2', '−3', '±0']);
  });

  it('keeps the two sides apart when their lines differ', () => {
    const f = { path: 'a.ts', level: 'conflict' as const, target: [], a: [[40, 58]] as [number, number][], b: [[41, 44], [57, 57]] as [number, number][] };
    const o = overlap({ files: [f] });
    expect(meetWords(o, f)).toBe('lines 40–58 in cart, lines 41–44, 57 in checkout');
    // The sentence then leaves the lines to that.
    expect(overlapSentence(o, people)).toBe('Conflict: Claude Code (cart) and Codex (checkout) both change a.ts');
    expect(lineWords([[7, 7]])).toBe('line 7');
    expect(lineWords([[1, 2], [4, 4], [6, 9], [12, 12], [20, 30]])).toBe('lines 1–2, 4, 6–9 and 2 more');
    expect(meetWords(o, { ...f, a: [], b: [] })).toBe('the whole file');
  });

  it('is quiet about a shared file and about what was dismissed', () => {
    expect(loud(overlap({ level: 'file' }))).toBe(false);
    expect(loud(overlap({ dismissed: true }))).toBe(false);
    const list = [
      overlap({ id: 'a', level: 'folder' }),
      overlap({ id: 'b', level: 'file' }),
      overlap({ id: 'c' }),
      overlap({ id: 'd', dismissed: true }),
      overlap({ id: 'e', a: side('x', 'S7'), b: side('y') }),
    ];
    expect(overlapsOf(list, 'S1').map((o) => o.id)).toEqual(['c', 'a']);
    expect([...list].sort(worstFirst).map((o) => o.level).slice(-2)).toEqual(['folder', 'file']);
  });

  it('counts on a chip without hiding the worst', () => {
    expect(chipWords([overlap()])).toBe('Conflict');
    expect(chipWords([overlap(), overlap()])).toBe('2 conflicts');
    expect(chipWords([overlap({ level: 'lines' }), overlap()])).toBe('2 overlaps');
  });
});

const node = (id: string, kind: MapNode['kind'], parent: string | null): MapNode => ({
  id, kind, parent, name: id, path: id, lines: 10, files: 1, changes: 0, binary: false, kids: 0,
  rect: [0, 0, 10, 10], ai: 0, mixed: 0, human: 0,
});

describe('overlaps and heat on the map', () => {
  const graph = new Graph();
  graph.apply({
    t: 'snapshot', ws: 'W', version: 1, root: 'W', world: [100, 100],
    nodes: [node('W', 'workspace', null), node('R', 'repo', 'W'), node('Q', 'repo', 'W'), node('D', 'folder', 'R')],
  });
  const c = (v: number): RGBA => [v, v, v, 1];
  const palette: Palette = {
    surface: c(0), sunken: c(0), raised: c(1), regionA: c(0.9), regionB: c(0.8), line: c(0.5), lineStrong: c(0.4),
    accent: c(0.3), warn: c(0.2), crit: c(0.25), ink: c(0), lens: [c(0.11), c(0.22), c(0.33), c(0.44), c(0.55)],
    human: c(0), ai: c(0), mixed: c(0), unknown: c(0),
  };

  it('rings the deepest region that is loaded, and a conflict outranks a warning', () => {
    // F isn't loaded: its folder carries the ring.
    expect([...overlapRegions(graph, [overlap()])]).toEqual([['D', 'crit']]);
    const two = [overlap(), overlap({ id: 'x', level: 'lines', files: [{ ...overlap().files[0]!, level: 'lines' }] })];
    expect([...overlapRegions(graph, two)]).toEqual([['D', 'crit']]);
    expect(overlapRegions(graph, [overlap({ dismissed: true })]).size).toBe(0);
    // The quiet files of a loud overlap stay quiet.
    const mixed = overlap({ files: [...overlap().files, { path: 'q', level: 'file', target: ['W', 'Q'], a: [], b: [] }] });
    expect([...overlapRegions(graph, [mixed]).keys()]).toEqual(['D']);
  });

  it('paints heat only under its own lens, and never moves a region', () => {
    const heat = new Map([['D', { at: NOW - MIN }], ['Q', { at: NOW - 300 * MIN }], ['R', { at: NOW - MIN }]]);
    const base = { graph, palette, selected: null, hovered: null, origin: [0, 0] as [number, number], heat, now: NOW };
    const at = (s: { data: Float32Array; count: number }, i: number) => [...s.data.slice(i * STRIDE, i * STRIDE + STRIDE)];
    const plain = buildScene({ ...base, lens: 'changes' });
    const hot = buildScene({ ...base, lens: 'agents', overlaps: new Map([['D', 'crit' as const]]) });
    const fills = (s: { data: Float32Array; count: number }) =>
      Array.from({ length: s.count }, (_, i) => Number(at(s, i)[4]?.toFixed(2)));
    // The open repo keeps its paper; the closed one and the folder are painted.
    expect(fills(hot).filter((f) => f === 0.55)).toHaveLength(1);
    expect(fills(hot).filter((f) => f === 0.22)).toHaveLength(1);
    expect(fills(plain).some((f) => [0.11, 0.22, 0.33, 0.44, 0.55].includes(f))).toBe(false);
    expect(hot.count).toBe(plain.count + 1);
    expect(at(hot, hot.count - 1)[10]).toBe(Ring.crit);
    for (let i = 0; i < plain.count; i++) expect(at(hot, i).slice(0, 4)).toEqual(at(plain, i).slice(0, 4));
  });
});

const step = (over: Partial<Step>): Step => ({
  kind: 'run', at: 0, ms: 10, count: 1, failed: 0, files: [], text: null, added: 0, removed: 0, ...over,
});
const turn = (id: number, steps: Step[] = [], over: Partial<Turn> = {}): Turn => ({
  id, start: id, end: id + 1, prompt: true, waited: 0, usage: null, steps, ...over,
});

describe('the timeline', () => {
  it('sums a turn up by what it changed, and by what it read only when it changed nothing', () => {
    expect(
      digest(turn(1, [
        step({ kind: 'read', files: ['a', 'b'], count: 9 }),
        step({ kind: 'edit', files: ['a.ts'], count: 4 }),
        step({ kind: 'edit', files: ['a.ts', 'b.ts'] }),
        step({ kind: 'run', text: 'npm test', count: 3, failed: 1 }),
        step({ kind: 'commit', sha: 'abc' }),
      ])),
    ).toBe('1 commit · edited 2 files · ran 3 commands, 1 failed');
    expect(digest(turn(1, [step({ kind: 'read', files: ['a', 'b'], count: 9 }), step({ kind: 'search', count: 2 })]))).toBe(
      'Read 2 files · searched 2 times',
    );
    expect(digest(turn(1))).toBe('Answered without using a tool');
    expect(digest(turn(1, [], { end: null }))).toBe('Thinking');
  });

  it('puts each step into words', () => {
    const say = (s: Partial<Step>) => {
      const w = stepWords(step(s));
      return `${w.say}${w.code ? ` [${w.code}]` : ''}${w.rest}`;
    };
    expect(say({ kind: 'edit', files: ['useCart.ts'], count: 4 })).toBe('Edited [useCart.ts] 4 times');
    expect(say({ kind: 'read', files: ['a', 'b', 'c'], count: 5 })).toBe('Read 3 files');
    expect(say({ text: 'npm test', count: 2 })).toBe('Ran [npm test] 2 times');
    expect(say({ kind: 'web', text: 'docs.rs' })).toBe('Opened [docs.rs]');
    expect(say({ kind: 'wait', text: 'Wants to run npm test', ms: null })).toBe('Waiting for you · Wants to run npm test');
    expect(say({ kind: 'commit', sha: '0123456789', text: 'cart: retry' })).toBe('Committed [0123456] cart: retry');
    expect(say({ kind: 'other', text: '' })).toBe('Used [a tool]');
  });

  it('keeps older turns when a newer page reaches them, and never leaves a gap', () => {
    const page = (ids: number[], more: number | null) => ({ turns: ids.map((i) => turn(i)), more });
    const ids = (p: { turns: Turn[] }) => p.turns.map((t) => t.id);
    expect(mergeTurns(null, page([3, 2], 2))).toEqual(page([3, 2], 2));
    const merged = mergeTurns(page([5, 4, 3, 2], null), page([6, 5, 4], 4));
    expect(ids(merged)).toEqual([6, 5, 4, 3, 2]);
    expect(merged.more).toBeNull();
    // Twenty turns later: what's shown no longer joins up.
    const jumped = mergeTurns(page([5, 4], 4), page([30, 29], 29));
    expect(ids(jumped)).toEqual([30, 29]);
    expect(jumped.more).toBe(29);
    expect(ids(mergeTurns(page([5], null), page([], null)))).toEqual([]);
  });
});

describe('the overview', () => {
  it('starts days at local midnight', () => {
    const starts = dayStarts(3, new Date(2026, 11, 23, 17, 5));
    expect(starts).toEqual([21, 22, 23].map((d) => new Date(2026, 11, d).getTime()));
    // Over a change of month, and never repeating or skipping one.
    expect(dayStarts(30, new Date(2026, 2, 3)).map((s) => new Date(s).getHours())).toEqual(Array(30).fill(0));
    expect(new Set(dayStarts(92, new Date(2026, 10, 15))).size).toBe(92);
  });

  const share = (model: string, repo: string | null, agent: string, usage: Partial<Usage>) => ({
    model, repo, repo_name: repo && `${repo}-name`, agent, usage: use(usage),
  });
  const days: UsageDay[] = [
    { start: 1, commits: 1, lines: 4, mixed: 0, by: [share('opus', 'R', 'claude-code', { cost: 30, output: 3 }), share('gpt', null, 'codex', { output: 50 })] },
    { start: 2, commits: 0, lines: 0, mixed: 0, by: [share('opus', 'Q', 'claude-code', { cost: 10, output: 1 })] },
  ];

  it('splits the same total three ways, and every way adds up', () => {
    for (const by of ['model', 'repo', 'agent'] as const) {
      const s = split(days, by, 'output');
      expect(s.reduce((n, x) => n + x.usage.output, 0)).toBe(54);
      expect(s.map((x) => x.days.reduce((a, b) => a + b, 0))).toEqual(s.map((x) => x.usage.output));
    }
    expect(split(days, 'model', 'cost').map((s) => [s.label, s.usage.cost, s.days])).toEqual([
      ['opus', 40, [30, 10]],
      ['gpt', null, [0, 0]],
    ]);
    expect(split(days, 'agent', 'output').map((s) => s.label)).toEqual(['Codex', 'Claude Code']);
    expect(split(days, 'repo', 'cost').map((s) => s.label)).toEqual(['R-name', 'Q-name', 'Outside its repos']);
  });

  it('folds a long tail into one row that says so', () => {
    const many: UsageDay[] = [{ start: 1, commits: 0, lines: 0, mixed: 0, by: Array.from({ length: 9 }, (_, i) => share(`m${i}`, 'R', 'codex', { cost: 9 - i, output: 1 })) }];
    const s = split(many, 'model', 'cost', 4);
    expect(s.map((x) => x.label)).toEqual(['m0', 'm1', 'm2', '6 more']);
    expect(sum(s.map((x) => x.usage)).cost).toBe(45);
    expect(s[3]?.days).toEqual([21]);
  });
});
