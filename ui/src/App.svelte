<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { app } from './lib/app.svelte.ts';
  import AddWorkspace from './lib/components/AddWorkspace.svelte';
  import CommandPalette from './lib/components/CommandPalette.svelte';
  import DetailsPanel from './lib/components/DetailsPanel.svelte';
  import Legend from './lib/components/Legend.svelte';
  import AgentsPanel from './lib/components/AgentsPanel.svelte';
  import MappedBar from './lib/components/MappedBar.svelte';
  import MapView from './lib/components/MapView.svelte';
  import StatusLayer from './lib/components/StatusLayer.svelte';
  import TopBar from './lib/components/TopBar.svelte';
  import ZoomControls from './lib/components/ZoomControls.svelte';
  import { neighbor, type Dir } from './lib/map/nav.ts';
  import { typing } from './lib/repo/keys.ts';
  import type { MapNode } from './lib/types.ts';

  onMount(() => {
    void app.start();
    const follow = () => app.followLink();
    addEventListener('hashchange', follow);
    return () => removeEventListener('hashchange', follow);
  });

  /** The git client loads the first time it's opened. */
  let repoView: Promise<typeof import('./lib/repo/RepoView.svelte')> | null = $state(null);
  $effect(() => {
    if (app.view === 'repo' && !repoView) repoView = import('./lib/repo/RepoView.svelte');
  });

  $effect(() => {
    const root = document.documentElement;
    if (app.theme === 'system') delete root.dataset.theme;
    else root.dataset.theme = app.theme;
  });

  /** Top-level regions: the repos, or groups when there are several. */
  function topLevel(): MapNode[] {
    const g = app.graph;
    if (!g.root) return [];
    const tops = g.kids(g.root);
    const only = tops[0];
    return g.groupHidden() && only ? g.kids(only.id) : tops;
  }

  function readingOrder(list: MapNode[]): MapNode[] {
    return [...list].sort((a, b) => a.rect[1] - b.rect[1] || a.rect[0] - b.rect[0]);
  }

  function choose(id: string | undefined): void {
    if (!id) return;
    app.select(id);
    app.controls?.reveal(id);
  }

  function move(dir: Dir): void {
    const g = app.graph;
    const cur = g.get(app.selected);
    if (!cur) {
      choose(readingOrder(topLevel())[0]?.id);
      return;
    }
    const siblings = (cur.parent ? g.kids(cur.parent) : []).filter((n) => n.id !== cur.id);
    const next = neighbor(cur.rect, siblings.map((n) => ({ id: n.id, rect: n.rect })), dir);
    if (next) choose(next);
  }

  function enter(): void {
    const g = app.graph;
    const cur = g.get(app.selected);
    if (!cur) {
      move('right');
      return;
    }
    if (cur.kind === 'file') {
      app.panel = true;
      return;
    }
    app.openContainers([cur.id]);
    app.controls?.flyTo(cur.id);
    const first = readingOrder(g.kids(cur.id))[0];
    if (first) app.select(first.id);
  }

  function up(): void {
    const g = app.graph;
    const cur = g.get(app.selected);
    if (!cur) {
      app.controls?.fit();
      return;
    }
    const parent = g.get(cur.parent);
    if (!parent || parent.kind === 'workspace' || (parent.kind === 'group' && g.groupHidden())) {
      app.select(null);
      app.controls?.fit();
      return;
    }
    app.select(parent.id);
    app.controls?.flyTo(parent.id);
  }


  /** Straight to one tab of the agents panel; again from inside closes it. */
  function agentsTab(tab: 'usage' | 'worktrees', target: HTMLElement | null): void {
    if (app.agents && !app.opened && app.agentsTab === tab && target?.closest?.('.agents')) {
      app.agents = false;
      return;
    }
    const already = app.agents;
    app.openAgents(tab);
    if (already) {
      void tick().then(() => document.querySelector<HTMLElement>('.agents [role="tab"][aria-selected="true"]')?.focus());
    }
  }

  function onKey(e: KeyboardEvent): void {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      if (app.phase !== 'ready') return;
      app.paletteMode = app.view === 'repo' ? 'repo' : 'search';
      app.palette = !app.palette;
      return;
    }
    if (app.palette || app.adding || typing(e.target) || app.phase !== 'ready') return;
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    // Open dialogs and menus keep their own keys.
    if (document.querySelector('dialog[open]') || document.querySelector('[role="menu"]')) return;
    const s = app.keys.feed(e.key);
    if (s === 'pending') {
      e.preventDefault();
      return;
    }
    if (s === 'g r' || s === 'g c' || s === 'g h') {
      e.preventDefault();
      if (s !== 'g r') app.repoIntent = s === 'g c' ? 'changes' : 'history';
      app.openRepo();
      return;
    }
    if (s === 'g m') {
      e.preventDefault();
      app.openMap();
      void tick().then(() => document.querySelector<HTMLElement>('.map')?.focus());
      return;
    }
    // The Repository view handles its own keys.
    if (app.view === 'repo') return;
    const target = e.target as HTMLElement | null;
    // Buttons on the map (agent markers) keep their own Enter and Space.
    const onMap =
      !target || target === document.body || (!!target.closest?.('.map') && !target.closest?.('button'));
    const arrows: Record<string, Dir> = { ArrowLeft: 'left', ArrowRight: 'right', ArrowUp: 'up', ArrowDown: 'down' };
    const dir = arrows[e.key];
    if (dir && onMap) {
      e.preventDefault();
      move(dir);
      return;
    }
    switch (e.key) {
      case '/':
        e.preventDefault();
        app.paletteMode = 'search';
        app.palette = true;
        break;
      case 'i':
      case 'I':
        app.panel = !app.panel;
        break;
      case 'f':
      case 'F':
        app.controls?.fit();
        break;
      case '+':
      case '=':
        app.controls?.zoom(1.6);
        break;
      case '-':
      case '_':
        app.controls?.zoom(1 / 1.6);
        break;
      case '1':
        app.lens = 'changes';
        break;
      case '2':
        app.lens = 'ai';
        break;
      case '3':
        app.lens = 'agents';
        break;
      case 'a':
      case 'A':
        // Open it, go to it if it's open elsewhere, close it from inside.
        if (!app.agents) app.openAgents();
        else if (target?.closest?.('.agents')) app.agents = false;
        else document.querySelector<HTMLElement>('.agents [role="tab"][aria-selected="true"]')?.focus();
        break;
      case 'w':
      case 'W':
        agentsTab('worktrees', target);
        break;
      case 'u':
      case 'U':
        agentsTab('usage', target);
        break;
      case 'Escape':
        // From a session back to the list it was opened from, then closed.
        if (app.agents && target?.closest?.('.agents')) {
          if (app.opened) app.opened = null;
          else app.agents = false;
        }
        else if (app.panel) app.panel = false;
        else if (app.agents) app.agents = false;
        else if (onMap) up();
        break;
      case 'Enter':
        if (onMap) {
          e.preventDefault();
          enter();
        }
        break;
      case 'Backspace':
        if (onMap) {
          e.preventDefault();
          up();
        }
        break;
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<h1 class="sr-only">Braid{app.workspace ? `: ${app.workspace.name}` : ''}</h1>
<div class="shell">
  <TopBar />
  <main class="stage" class:mapped={app.shownChange && app.view === 'map'}>
    {#if app.phase === 'ready'}
      <div class="layer" inert={app.view === 'repo'}>
        <MapView />
        {#if app.shownChange}
          <MappedBar shown={app.shownChange} />
        {/if}
        <Legend />
        <ZoomControls />
        {#if app.panel && app.view === 'map'}
          <DetailsPanel />
        {/if}
        {#if app.agents && app.view === 'map'}
          <AgentsPanel />
        {/if}
      </div>
      {#if app.view === 'repo' && repoView}
        {#await repoView}
          <p class="loading" role="status">Opening the repository view…</p>
        {:then m}
          <m.default />
        {:catch}
          <p class="loading" role="alert">Braid couldn’t load the repository view. Reload the page to try again.</p>
        {/await}
      {/if}
    {/if}
    <StatusLayer />
  </main>
</div>
<CommandPalette />
{#if app.adding}
  <AddWorkspace dialog />
{/if}

<style>
  .shell {
    height: 100%;
    display: grid;
    grid-template-rows: var(--topbar-height) minmax(0, 1fr);
  }
  .stage {
    position: relative;
    min-height: 0;
    overflow: hidden;
  }
  /* The panels make room for the bar that says what the map shows. */
  .stage.mapped {
    --map-top: 48px;
  }
  .layer {
    position: absolute;
    inset: 0;
  }
  .loading {
    position: absolute;
    inset: 0;
    z-index: 5;
    margin: 0;
    display: grid;
    place-items: center;
    background: var(--surface);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
</style>
