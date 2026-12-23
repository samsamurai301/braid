<script lang="ts">
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import InboxIcon from '@lucide/svelte/icons/inbox';
  import PanelRight from '@lucide/svelte/icons/panel-right';
  import Search from '@lucide/svelte/icons/search';
  import { app } from '../app.svelte.ts';
  import { formatNumber, isMac } from '../format.ts';
  import { LENSES } from '../map/lens.ts';
  import type { MapNode } from '../types.ts';
  import Mark from './Mark.svelte';

  const shortcut = isMac() ? '⌘K' : 'Ctrl K';

  const crumbs = $derived.by((): MapNode[] => {
    void app.rev;
    if (!app.selected) return [];
    const hidden = app.graph.groupHidden();
    return app.graph
      .lineage(app.selected)
      .filter((n) => n.kind !== 'workspace' && !(n.kind === 'group' && hidden));
  });

  /** The room between the view switch and the search. */
  let room = $state(0);
  /** About how wide the crumbs come out: a letter, a crumb's padding, a "/". */
  const wide = (list: (MapNode | null)[]): number =>
    list.reduce((w, c) => w + (c?.name.length ?? 1) * 7.5 + 8, 0) + (list.length - 1) * 12;
  /** The whole path when it fits; else its ends, the file last of all to go. */
  const shown = $derived.by((): (MapNode | null)[] => {
    const first = crumbs[0] ?? null;
    const ways: (MapNode | null)[][] = [crumbs];
    if (crumbs.length > 3) ways.push([first, null, ...crumbs.slice(-2)]);
    if (crumbs.length > 2) ways.push([first, null, ...crumbs.slice(-1)]);
    if (crumbs.length > 1) ways.push([null, ...crumbs.slice(-1)]);
    return ways.find((w) => wide(w) <= room) ?? ways.at(-1) ?? [];
  });
  const hiddenPath = $derived(crumbs.filter((c) => !shown.includes(c)).map((c) => c.name).join(' / '));

  const root = $derived.by(() => {
    void app.rev;
    return app.graph.get(app.graph.root) ?? null;
  });

  function go(n: MapNode): void {
    app.select(n.id);
    app.controls?.flyTo(n.id);
  }

  const waiting = $derived(app.sessions.filter((s) => s.inbox).length);
  const live = $derived(app.sessions.filter((s) => s.state !== 'ended').length);

  function toggleAgents(): void {
    // The agents panel lives on the map.
    if (app.view === 'repo') {
      app.openMap();
      app.openAgents(waiting > 0 ? 'inbox' : app.agentsTab);
      return;
    }
    if (app.agents) app.agents = false;
    else app.openAgents(waiting > 0 ? 'inbox' : app.agentsTab);
  }

  function openPalette(mode: 'search' | 'workspaces' | 'repo'): void {
    app.paletteMode = mode;
    app.palette = true;
  }
</script>

<header class="bar">
  <div class="brand">
    <Mark />
    <span class="wordmark">Braid</span>
  </div>

  {#if app.workspace}
    <!-- Switch workspaces, or add one. -->
    <button
      class="ws bd-btn bd-btn--ghost bd-btn--sm"
      aria-label="Workspace {app.workspace.name}: switch or add"
      onclick={() => openPalette('workspaces')}
    >
      <span class="ws-name">{app.workspace.name}</span>
      <ChevronDown size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>
  {/if}

  {#if app.phase === 'ready'}
    <div class="bd-lensbar views" role="group" aria-label="View">
      <button class="bd-lens" aria-pressed={app.view === 'map'} aria-keyshortcuts="g m" title="Map (g m)" onclick={() => app.openMap()}>
        Map
      </button>
      <button
        class="bd-lens"
        aria-pressed={app.view === 'repo'}
        aria-keyshortcuts="g r"
        title="Repository: the git client (g r)"
        onclick={() => app.openRepo()}>Repository</button
      >
    </div>
  {/if}

  <nav class="crumbs" aria-label="Location" class:gone={app.view === 'repo'} bind:clientWidth={room}>
    {#each shown as c, i (c?.id ?? 'more')}
      {#if i > 0}<span class="sep" aria-hidden="true">/</span>{/if}
      {#if c}
        <button
          class="crumb"
          class:repo={c.kind === 'repo'}
          aria-current={i === shown.length - 1 ? 'location' : undefined}
          onclick={() => go(c)}>{c.name}</button
        >
      {:else}
        <span class="more" title={hiddenPath}>…</span>
      {/if}
    {/each}
  </nav>

  <button
    class="search bd-btn"
    onclick={() => openPalette(app.view === 'repo' ? 'repo' : 'search')}
    aria-keyshortcuts="Meta+K Control+K /"
    disabled={app.phase !== 'ready'}
  >
    <Search size={16} strokeWidth={1.5} aria-hidden="true" />
    <span class="search-text">{app.view === 'repo' ? 'Run a git action' : 'Fly to a file or folder'}</span>
    <kbd class="bd-kbd">{shortcut}</kbd>
  </button>

  <div class="bd-lensbar lenses" role="group" aria-label="Lens" class:gone={app.view === 'repo'}>
    {#each LENSES as lens, i (lens.id)}
      <button
        class="bd-lens"
        aria-pressed={app.lens === lens.id}
        aria-disabled={lens.unavailable ? 'true' : undefined}
        aria-describedby={lens.unavailable ? `why-${lens.id}` : undefined}
        title={lens.unavailable ?? `${lens.label} (${i + 1})`}
        aria-keyshortcuts={lens.unavailable ? undefined : `${i + 1}`}
        onclick={() => {
          if (!lens.unavailable) app.lens = lens.id;
        }}>{lens.label}</button
      >
      {#if lens.unavailable}<span id="why-{lens.id}" class="sr-only">{lens.unavailable}</span>{/if}
    {/each}
  </div>

  <div class="end">
    {#if app.phase === 'ready' && app.status === 'closed'}
      <span class="bd-badge bd-badge--warn">Offline</span>
    {:else if root}
      <span class="totals" title="Lines changed in the last 24 hours, across {formatNumber(root.files)} files">
        <strong>{formatNumber(root.changes)}</strong> {root.changes === 1 ? 'line' : 'lines'} changed in 24 h
      </span>
    {/if}
    {#if app.phase === 'ready'}
      <button
        class="agents-toggle bd-btn bd-btn--ghost"
        aria-pressed={app.agents}
        aria-label={waiting > 0 ? `Agents panel, ${waiting} need${waiting === 1 ? 's' : ''} you` : 'Agents panel'}
        aria-keyshortcuts="A"
        title="Agents: inbox and fleet (A)"
        onclick={toggleAgents}
      >
        <InboxIcon size={20} strokeWidth={1.5} aria-hidden="true" />
        <span class="agents-label">Agents</span>
        {#if waiting > 0}
          <span class="bd-badge bd-badge--warn">{waiting} need{waiting === 1 ? 's' : ''} you</span>
        {:else if live > 0}
          <span class="live">{live} live</span>
        {/if}
      </button>
    {/if}
    <button
      class="panel-toggle bd-btn bd-btn--ghost"
      class:gone={app.view === 'repo'}
      aria-pressed={app.panel}
      aria-label="Details"
      title="Details (I)"
      onclick={() => (app.panel = !app.panel)}
    >
      <PanelRight size={20} strokeWidth={1.5} aria-hidden="true" />
    </button>
  </div>
</header>

<style>
  .bar {
    height: var(--topbar-height);
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: 0 var(--space-2) 0 var(--space-4);
    background: var(--surface-raised);
    border-bottom: 1px solid var(--line);
    min-width: 0;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex: none;
  }
  .wordmark {
    font: 800 var(--heading-size) / var(--heading-line) var(--font-display);
    letter-spacing: -0.01em;
  }
  .ws {
    flex: none;
    max-width: 220px;
    margin-left: var(--space-1);
    padding-left: var(--space-3);
    box-shadow: inset 1px 0 0 var(--line);
    border-radius: 0 var(--radius-md) var(--radius-md) 0;
  }
  .ws-name {
    font: var(--title-weight) var(--body-sm-size) / var(--body-sm-line) var(--font-display);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .crumbs {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: var(--space-1);
    overflow: hidden;
    white-space: nowrap;
  }
  .sep,
  .more {
    color: var(--ink-faint);
    font: var(--body-sm);
  }
  .crumb {
    font: var(--body-sm);
    color: var(--ink-muted);
    background: none;
    border: 0;
    padding: 2px var(--space-1);
    border-radius: var(--radius-sm);
    cursor: pointer;
    flex: 0 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .crumb:hover {
    background: var(--surface-sunken);
    color: var(--ink);
  }
  .crumb[aria-current] {
    color: var(--ink);
    font-weight: 600;
  }
  .crumb.repo {
    font: var(--title-weight) var(--body-sm-size) / var(--body-sm-line) var(--font-display);
  }
  .search {
    flex: 0 1 300px;
    min-width: 40px;
    justify-content: flex-start;
    background: var(--surface-sunken);
    border-color: var(--line);
    color: var(--ink-muted);
    font-weight: 400;
  }
  .search:hover {
    border-color: var(--line-strong);
    background: var(--surface-sunken);
  }
  .search:disabled {
    cursor: default;
    opacity: 0.6;
  }
  .search-text {
    flex: 1;
    text-align: left;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .bd-lensbar {
    flex: none;
  }
  .views .bd-lens:not([aria-pressed='true']):hover {
    color: var(--ink);
  }
  .gone {
    display: none !important;
  }
  .crumbs:not(:empty) + .search {
    flex-basis: 220px;
  }
  .crumbs.gone + .search {
    margin-left: auto;
  }
  .bd-lens[aria-disabled='true'] {
    cursor: not-allowed;
    color: var(--ink-muted);
  }
  .bd-lens:not([aria-disabled='true']):not([aria-pressed='true']):hover {
    color: var(--ink);
  }
  .end {
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .totals {
    font: var(--body-sm);
    color: var(--ink-muted);
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .totals strong {
    color: var(--ink);
    font-weight: 600;
  }
  .panel-toggle {
    width: 36px;
    padding: 0;
    justify-content: center;
    color: var(--ink-muted);
  }
  .panel-toggle[aria-pressed='true'],
  .agents-toggle[aria-pressed='true'] {
    background: var(--accent-soft);
    color: var(--ink);
  }
  .agents-toggle {
    color: var(--ink-muted);
    padding: 0 var(--space-2);
  }
  .agents-label {
    color: var(--ink);
  }
  .live {
    font: var(--code-sm);
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
  }
  .agents-toggle:focus-visible,
  .panel-toggle:focus-visible,
  .crumb:focus-visible,
  .ws:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }

  @media (max-width: 1080px) {
    .totals {
      display: none;
    }
  }
  @media (max-width: 860px) {
    .agents-label,
    .live,
    .search-text,
    .search kbd {
      display: none;
    }
    .search {
      flex: none;
      width: 36px;
      justify-content: center;
      padding: 0;
    }
  }
  @media (max-width: 640px) {
    .crumbs,
    .wordmark {
      display: none;
    }
    .bar {
      gap: var(--space-2);
      padding-left: var(--space-3);
    }
    .ws {
      margin-left: 0;
      box-shadow: none;
    }
  }
</style>
