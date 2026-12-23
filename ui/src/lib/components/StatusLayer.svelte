<script lang="ts">
  import { app } from '../app.svelte.ts';
  import AddWorkspace from './AddWorkspace.svelte';

  const root = $derived.by(() => {
    void app.rev;
    return app.graph.get(app.graph.root) ?? null;
  });
  const offline = $derived(app.phase === 'ready' && app.status === 'closed');

  // What stays until something is done about it takes its own room in the
  // Repository view, where it would lie on the buttons. The map is under it.
  let stays = $state(0);
  $effect(() => {
    app.bannerRoom = app.view === 'repo' ? stays : 0;
  });
</script>

{#if app.phase === 'signin'}
  <div class="center">
    <section class="card">
      <h2>Open Braid from your terminal</h2>
      <p>Run <code>braid open</code> in a terminal. It signs this tab in.</p>
    </section>
  </div>
{:else if app.phase === 'expired'}
  <div class="center">
    <section class="card">
      <h2>This link has expired</h2>
      <p>Run <code>braid open</code> again. Each link works once, within a minute.</p>
    </section>
  </div>
{:else if app.phase === 'unreachable'}
  <div class="center">
    <section class="card">
      <h2>Braid can't reach the daemon</h2>
      <p>Run <code>braid open</code> or restart the app.</p>
      <button class="bd-btn bd-btn--primary" onclick={() => app.start()}>Try again</button>
    </section>
  </div>
{:else if app.phase === 'empty'}
  <div class="center">
    <AddWorkspace />
  </div>
{:else if app.phase === 'ready' && root && root.files === 0 && app.graph.version !== null}
  <div class="center">
    <section class="card">
      <h2>No files to map yet</h2>
      <p>The repos in <code>braid.toml</code> have no files. Add some, or run <code>braid init</code> again to find new repos.</p>
    </section>
  </div>
{:else if app.phase === 'ready' && !root}
  <p class="loading" aria-live="polite">Loading the map…</p>
{/if}

<div class="banners" class:docked={app.view === 'repo'} bind:clientHeight={stays}>
{#if app.gitProblem && !offline}
  <div class="banner" role="alert">
    <span class="bd-badge bd-badge--warn">Git</span>
    <span>{app.gitProblem}</span>
    <button class="bd-btn bd-btn--sm" onclick={() => void app.checkGit()}>Check again</button>
    <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (app.gitProblem = null)}>Hide</button>
  </div>
{/if}
{#if offline}
  <div class="banner" role="status">
    <span class="bd-badge bd-badge--warn">Offline</span>
    <span>Braid can't reach the daemon. Run <code>braid open</code> or restart the app. Retrying…</span>
  </div>
{:else if app.message && app.phase === 'ready'}
  <div class="banner" role="status">
    <span class="bd-badge bd-badge--crit">Error</span>
    <span>{app.message}</span>
  </div>
{/if}
</div>
{#if app.notice && !offline && !(app.message && app.phase === 'ready')}
  <div class="banners passing" style:--room="{stays}px">
    <div class="banner" role="status">
      <span>{app.notice}</span>
    </div>
  </div>
{/if}

<style>
  .center {
    position: absolute;
    inset: 0;
    z-index: 5;
    display: grid;
    place-items: center;
    padding: var(--space-6) var(--space-4);
    background: var(--surface);
  }
  .card {
    max-width: 44ch;
    display: grid;
    gap: var(--space-3);
    justify-items: start;
  }
  h2 {
    margin: 0;
    font: var(--title);
  }
  p {
    margin: 0;
    font: var(--body);
    color: var(--ink-muted);
  }
  code {
    font: var(--code);
    color: var(--ink);
    background: var(--surface-sunken);
    border-radius: var(--radius-sm);
    padding: 0 var(--space-1);
  }
  .loading {
    position: absolute;
    inset: 0;
    margin: auto;
    height: fit-content;
    text-align: center;
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .banners {
    position: absolute;
    top: calc(var(--space-2) + var(--map-top, 0px));
    left: 50%;
    transform: translateX(-50%);
    z-index: 6;
    width: max-content;
    max-width: calc(100% - 2 * var(--space-4));
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--space-2);
  }
  .passing {
    top: calc(var(--space-2) + var(--map-top, 0px) + var(--room, 0px));
  }
  .docked {
    top: 0;
    left: 0;
    transform: none;
    width: 100%;
    max-width: none;
    align-items: stretch;
    gap: 0;
  }
  .docked .banner {
    justify-content: center;
    border-width: 0 0 1px;
    border-radius: 0;
    box-shadow: none;
  }
  .banner .bd-btn {
    flex: none;
    white-space: nowrap;
  }
  .banner {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    box-shadow: var(--shadow-pop);
    font: var(--body-sm);
  }
  .bd-btn:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
</style>
