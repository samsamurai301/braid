<script lang="ts">
  // One file's diff as it was fetched: an error, still loading, nothing to
  // show (and why), or the diff itself.
  import type { DiffFile } from '../types.ts';
  import DiffView from './DiffView.svelte';
  import EmptyDiff from './EmptyDiff.svelte';

  let {
    shown,
    error = null,
    side = null,
    oldRev = null,
    newRev = null,
    onLoadAll,
  }: {
    /** Null until braidd answers. An answer without a file means git found
     * nothing to show in it. */
    shown: { file: DiffFile | null } | null;
    error?: string | null;
    side?: 'work' | 'index' | null;
    oldRev?: string | null;
    newRev?: string | null;
    onLoadAll?: () => void;
  } = $props();
</script>

{#if error}
  <p class="msg" role="alert">{error}</p>
{:else if !shown}
  <p class="msg">Loading the diff…</p>
{:else if shown.file}
  <DiffView file={shown.file} {side} {oldRev} {newRev} {onLoadAll} />
{:else}
  <EmptyDiff />
{/if}

<style>
  .msg {
    margin: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
</style>
