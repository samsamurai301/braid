<script lang="ts">
  // A panel over the right of the Repository view: an agent's review, the
  // LFS locks. Escape (handled by the view) or the close button closes it;
  // focus starts on close and goes back where it was.
  import X from '@lucide/svelte/icons/x';
  import { onMount, type Snippet } from 'svelte';
  import { repo } from '../store.svelte.ts';

  let { title, children }: { title: string; children: Snippet } = $props();
  let panel = $state<HTMLElement>();
  let from: HTMLElement | null = null;

  onMount(() => {
    from = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    panel?.querySelector<HTMLElement>('.close')?.focus();
    return () => {
      if (from?.isConnected) from.focus();
    };
  });

  function close(): void {
    repo.panel = null;
  }
</script>

<!-- Escape closes it through the Repository view's own keys. -->
<aside class="side-panel" aria-label={title} bind:this={panel}>
  <header>
    <h2>{title}</h2>
    <button class="close bd-btn bd-btn--ghost bd-btn--sm" aria-label="Close {title}" onclick={close}>
      <X size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>
  </header>
  <div class="content">{@render children()}</div>
</aside>

<style>
  .side-panel {
    position: absolute;
    top: var(--space-2);
    right: var(--space-2);
    bottom: var(--space-2);
    z-index: 20;
    width: min(calc(var(--panel-width) * 1.5), calc(100% - 2 * var(--space-2)));
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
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
  .content {
    overflow: auto;
    min-height: 0;
  }
</style>
