import { afterEach, describe, expect, it } from 'vitest';
import { app } from '../src/lib/app.svelte.ts';
import { paletteActions } from '../src/lib/palette.ts';

describe('the palette in the Repository view', () => {
  const calls: string[] = [];
  const controls = new Proxy({}, { get: (_t, name) => () => calls.push(String(name)) }) as typeof app.controls;

  afterEach(() => {
    app.view = 'map';
    app.agents = app.panel = app.worktreeForm = false;
    app.lens = 'changes';
    app.controls = null;
    calls.length = 0;
  });

  function run(id: string): void {
    app.view = 'repo';
    app.controls = controls;
    const item = paletteActions().find((a) => a.id === id);
    if (!item) throw new Error(`no action ${id}`);
    item.run();
  }

  it('shows the map before acting on it', () => {
    for (const [id, tab] of [['a:inbox', 'inbox'], ['a:fleet', 'fleet'], ['a:worktrees', 'worktrees']] as const) {
      run(id);
      expect([id, app.view, app.agents, app.agentsTab]).toEqual([id, 'map', true, tab]);
    }
    run('a:new-worktree');
    expect([app.view, app.worktreeForm]).toEqual(['map', true]);
    run('a:ai');
    expect([app.view, app.lens]).toEqual(['map', 'ai']);
    run('a:panel');
    expect([app.view, app.panel]).toEqual(['map', true]);
    for (const [id, name] of [['a:fit', 'fit'], ['a:in', 'zoom'], ['a:out', 'zoom']] as const) {
      run(id);
      expect([id, app.view, calls.at(-1)]).toEqual([id, 'map', name]);
    }
  });

  it('stays in the Repository view for what has nothing to do with the map', () => {
    run('w:add');
    expect([app.view, app.adding]).toEqual(['repo', true]);
    app.adding = false;
  });
});
