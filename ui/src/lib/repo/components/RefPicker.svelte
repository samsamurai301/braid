<script lang="ts">
  // Which branches, remotes and tags the graph shows, and the stashes. With "All", ticks
  // hide what's unticked and new branches appear by themselves; from "Only
  // the current branch" on, ticks pick what to show.
  import { repo } from '../store.svelte.ts';
  import { isShown, knownRefs, setShown, type KnownRef } from '../shown.ts';
  import { plural } from '../text.ts';

  /** Rows drawn; the filter finds the rest. */
  const MAX = 200;
  const KINDS: { kind: KnownRef['kind']; label: string }[] = [
    { kind: 'branch', label: 'Branches' },
    { kind: 'remote', label: 'Remote branches' },
    { kind: 'tag', label: 'Tags' },
    { kind: 'stash', label: 'Saved work' },
  ];

  let filter = $state('');
  let field = $state<HTMLInputElement>();
  let panel = $state<HTMLElement>();

  const known = $derived(repo.refs ? knownRefs(repo.refs) : []);
  const matching = $derived(known.filter((k) => k.name.toLowerCase().includes(filter.trim().toLowerCase())));
  const rows = $derived(matching.slice(0, MAX));
  const scope = $derived(repo.query.scope);

  function close(): void {
    repo.choosing = false;
    document.getElementById('ref-picker-button')?.focus();
  }

  $effect(() => {
    field?.focus();
    const el = panel;
    const key = (e: KeyboardEvent): void => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      close();
    };
    el?.addEventListener('keydown', key);
    return () => el?.removeEventListener('keydown', key);
  });

  function toggle(k: KnownRef, on: boolean): void {
    repo.setQuery(setShown(repo.query, k.full, on, known));
  }
</script>

<div class="picker" id="ref-picker" role="group" aria-label="Branches in the graph" bind:this={panel}>
  <div class="top">
    <input
      type="search"
      bind:this={field}
      bind:value={filter}
      placeholder="Find a branch or tag"
      aria-label="Find a branch or tag"
      autocomplete="off"
      spellcheck="false"
    />
    <button
      class="bd-btn bd-btn--sm bd-btn--ghost"
      aria-pressed={scope === 'all' && !repo.query.hide.length}
      onclick={() => repo.setQuery({ scope: 'all', refs: [], hide: [] })}>Show all</button
    >
    <button class="bd-btn bd-btn--sm bd-btn--ghost" aria-pressed={scope === 'head'} onclick={() => repo.setQuery({ scope: 'head', refs: [] })}
      >Only the current branch</button
    >
    <button class="bd-btn bd-btn--sm" onclick={close}>Done</button>
  </div>
  <p class="hint">
    {#if scope === 'all'}Untick a branch to hide it. New branches show up by themselves.
    {:else}Tick the branches to show. New ones stay out until you tick them.{/if}
  </p>
  <div class="list">
    {#each KINDS as { kind, label } (kind)}
      {@const some = rows.filter((k) => k.kind === kind)}
      {#if some.length}
        <fieldset>
          <legend>{label}</legend>
          {#each some as k (k.full)}
            <label>
              <!-- What is checked out is always in the graph with every branch. -->
              <input
                type="checkbox"
                checked={isShown(repo.query, k.full) || (k.current && scope !== 'refs')}
                disabled={k.current && scope !== 'refs'}
                onchange={(e) => toggle(k, e.currentTarget.checked)}
              />
              <span>{k.name}</span>
              {#if k.current}<span class="note">checked out</span>{/if}
            </label>
          {/each}
        </fieldset>
      {/if}
    {/each}
    {#if !matching.length}<p class="hint">No branch or tag matches.</p>{/if}
    {#if matching.length > MAX}<p class="hint">{plural(matching.length - MAX, 'more match', 'more match')}. Type to find them.</p>{/if}
  </div>
</div>

<style>
  .picker {
    flex: none;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    max-height: 45%;
    min-height: 0;
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--line);
    background: var(--surface);
  }
  .top {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  input[type='search'] {
    flex: 1;
    min-width: 120px;
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    height: 28px;
    padding: 0 var(--space-2);
  }
  .bd-btn[aria-pressed='true'] {
    background: var(--accent-soft);
  }
  .hint {
    margin: 0;
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .list {
    flex: 1;
    min-height: 0;
    overflow: auto;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  fieldset {
    margin: 0 0 var(--space-2);
    padding: 0;
    border: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    column-gap: var(--space-3);
  }
  legend {
    padding: 0;
    font: var(--label);
    color: var(--ink-muted);
  }
  label {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    min-height: 26px;
    font: var(--code-sm);
    color: var(--ink);
  }
  label span:first-of-type {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .note {
    flex: none;
    color: var(--ink-muted);
  }
  input[type='checkbox'] {
    flex: none;
    accent-color: var(--accent);
  }
</style>
