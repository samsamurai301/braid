<script lang="ts">
  // What to say when a file's diff has nothing in it, and the way out when
  // that's because whitespace is ignored.
  import { emptyReason } from '../diff.ts';
  import { repo } from '../store.svelte.ts';
  import type { DiffFile } from '../types.ts';

  let { file = null }: { file?: DiffFile | null } = $props();

  const why = $derived(emptyReason(file, repo.ws));
</script>

<div class="none">
  <p role="status">{why.text}</p>
  {#if why.whitespace}
    <button class="bd-btn bd-btn--sm" onclick={() => (repo.ws = 'none')}>Show whitespace changes</button>
  {/if}
</div>

<style>
  .none {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    align-content: flex-start;
    gap: var(--space-3);
    padding: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  p {
    margin: 0;
  }
</style>
