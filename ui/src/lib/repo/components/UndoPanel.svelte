<script lang="ts">
  // What Braid can undo in this checkout, newest first. Each action stands
  // by itself: it can be undone as long as nothing it moved has moved
  // since, and says why when it can't.
  import { ago } from '../../format.ts';
  import { failure } from '../api.ts';
  import { repo } from '../store.svelte.ts';
  import type { UndoEntry } from '../types.ts';
  import SidePanel from './SidePanel.svelte';

  let list = $state.raw<UndoEntry[] | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const api = repo.api;
    void repo.version;
    if (!api) return;
    let gone = false;
    api
      .undoList()
      .then((l) => {
        if (gone) return;
        list = l;
        error = null;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });
</script>

<SidePanel title="What can be undone">
  {#if error}<p class="msg" role="alert">{error}</p>{/if}
  {#if !list}
    {#if !error}<p class="msg" role="status">Looking…</p>{/if}
  {:else if !list.length}
    <p class="msg">Nothing yet. Commits, branches, merges, rebases, stashes and discards you do in Braid show up here.</p>
  {:else}
    <ol>
      {#each list as u (u.id)}
        <li>
          <div class="what">
            <span class="title">{u.title}</span>
            <span class="when">{ago(u.time / 1000)}</span>
            {#if u.why}<span class="why">{u.why}</span>{/if}
          </div>
          {#if u.available}
            <button class="bd-btn bd-btn--sm" aria-label="Undo {u.title}" onclick={() => repo.undoEntry(u)}>Undo</button>
          {/if}
        </li>
      {/each}
    </ol>
  {/if}
</SidePanel>

<style>
  .msg {
    margin: 0;
    padding: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--line);
    font: var(--body-sm);
  }
  .what {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0 var(--space-2);
  }
  .title {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .when {
    color: var(--ink-faint);
  }
  .why {
    flex-basis: 100%;
    color: var(--ink-muted);
  }
</style>
