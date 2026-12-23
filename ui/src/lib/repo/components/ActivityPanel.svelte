<script lang="ts">
  // Git activity: every git command braidd ran for this workspace, newest
  // first, with progress, output and a way to cancel what's running.
  import X from '@lucide/svelte/icons/x';
  import { onMount } from 'svelte';
  import { ago } from '../../format.ts';
  import { app } from '../../app.svelte.ts';
  import { activities, cancelActivity, failure } from '../api.ts';
  import { repo } from '../store.svelte.ts';
  import type { Activity } from '../types.ts';

  let open = $state<Set<string>>(new Set());
  let error = $state<string | null>(null);
  let panel = $state<HTMLElement>();
  let now = $state(Date.now());

  onMount(() => {
    const ws = app.ws;
    if (ws) {
      activities(ws)
        .then((list) => {
          for (const a of list) app.noteActivity(a);
        })
        .catch((e: unknown) => (error = failure(e).message));
    }
    panel?.querySelector<HTMLElement>('.close')?.focus();
    const t = setInterval(() => (now = Date.now()), 15_000);
    return () => clearInterval(t);
  });

  const list = $derived(app.activities);

  function close(): void {
    repo.activityOpen = false;
  }

  function badge(a: Activity): { cls: string; text: string } {
    switch (a.state) {
      case 'running':
        return { cls: 'bd-badge--accent', text: a.progress !== null ? `Running, ${Math.round(a.progress * 100)}%` : 'Running' };
      case 'ok':
        return { cls: 'bd-badge--ok', text: 'Done' };
      case 'failed':
        return { cls: 'bd-badge--crit', text: 'Failed' };
      case 'cancelled':
        return { cls: '', text: 'Cancelled' };
    }
  }

  /** Failed commands show their output unless closed; others the other way. */
  const shown = (a: Activity): boolean => open.has(a.id) !== (a.state === 'failed');

  function took(a: Activity): string {
    const ms = (a.ended ?? now) - a.started;
    return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;
  }

  async function cancel(a: Activity): Promise<void> {
    try {
      await cancelActivity(a.id);
    } catch (e) {
      error = failure(e).message;
    }
  }
</script>

<aside class="activity" aria-label="Git activity" bind:this={panel}>
  <header>
    <h2>Git activity</h2>
    <button class="close bd-btn bd-btn--ghost bd-btn--sm" aria-label="Close git activity" onclick={close}>
      <X size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>
  </header>
  {#if error}<p class="msg" role="alert">{error}</p>{/if}
  <ol>
    {#each list as a (a.id)}
      {@const b = badge(a)}
      <li class={a.state}>
        <div class="top">
          <span class="title">{a.title}</span>
          <span class="bd-badge {b.cls}">{b.text}</span>
        </div>
        {#if a.command}
          <code class="cmd">{a.command}</code>
        {:else if a.state !== 'running'}
          <span class="cmd">No command changed anything.</span>
        {/if}
        {#if a.state === 'running' && a.progress !== null}
          <progress max="1" value={a.progress} aria-label="{a.title} progress"></progress>
        {/if}
        <div class="meta">
          <span>{ago(a.started / 1000, now / 1000)}</span>
          <span>{took(a)}</span>
          {#if a.output.trim()}
            <button
              class="bd-btn bd-btn--sm bd-btn--ghost"
              aria-expanded={shown(a)}
              onclick={() => {
                const next = new Set(open);
                if (next.has(a.id)) next.delete(a.id);
                else next.add(a.id);
                open = next;
              }}>{shown(a) ? 'Hide output' : 'Show output'}</button
            >
          {/if}
          {#if a.state === 'running' && a.can_cancel}
            <button class="bd-btn bd-btn--sm bd-btn--danger" onclick={() => void cancel(a)}>Cancel</button>
          {/if}
        </div>
        {#if shown(a) && a.output.trim()}
          <pre class="out">{a.output}</pre>
        {/if}
      </li>
    {:else}
      <li class="none">No git commands yet. Fetches, pushes, commits and every other action Braid runs show up here.</li>
    {/each}
  </ol>
</aside>

<style>
  .activity {
    position: absolute;
    top: var(--space-2);
    right: var(--space-2);
    bottom: var(--space-2);
    z-index: 20;
    width: min(var(--panel-width), calc(100% - 2 * var(--space-2)));
    display: flex;
    flex-direction: column;
    background: var(--surface-raised);
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-raised);
  }
  header {
    display: flex;
    align-items: center;
    padding: var(--space-3) var(--space-3) var(--space-2) var(--space-4);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    flex: 1;
    margin: 0;
    font: var(--heading);
  }
  .close {
    width: 28px;
    padding: 0;
    justify-content: center;
  }
  ol {
    flex: 1;
    min-height: 0;
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
  }
  li {
    display: grid;
    gap: var(--space-1);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--line);
    font: var(--body-sm);
  }
  .top {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .title {
    flex: 1;
    font-weight: 600;
  }
  .cmd {
    font: var(--code-sm);
    color: var(--ink-muted);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  progress {
    width: 100%;
    height: 6px;
    accent-color: var(--accent);
  }
  .meta {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    color: var(--ink-faint);
    font: var(--code-sm);
  }
  .out {
    margin: 0;
    max-height: 220px;
    overflow: auto;
    font: var(--code-sm);
    white-space: pre-wrap;
    background: var(--surface-sunken);
    border-radius: var(--radius-sm);
    padding: var(--space-2);
  }
  .none,
  .msg {
    color: var(--ink-muted);
    font: var(--body-sm);
    padding: var(--space-4);
    margin: 0;
  }
</style>
