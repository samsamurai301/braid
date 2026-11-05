<script lang="ts">
  import Minus from '@lucide/svelte/icons/minus';
  import Plus from '@lucide/svelte/icons/plus';
  import Scan from '@lucide/svelte/icons/scan';
  import { app } from '../app.svelte.ts';
</script>

<div class="zoom" role="group" aria-label="Zoom">
  <button class="bd-btn bd-btn--sm" aria-label="Zoom in" title="Zoom in (+)" onclick={() => app.controls?.zoom(1.6)}>
    <Plus size={16} strokeWidth={1.5} aria-hidden="true" />
  </button>
  <button class="bd-btn bd-btn--sm" aria-label="Zoom out" title="Zoom out (−)" onclick={() => app.controls?.zoom(1 / 1.6)}>
    <Minus size={16} strokeWidth={1.5} aria-hidden="true" />
  </button>
  <button class="bd-btn bd-btn--sm" aria-label="Fit workspace" title="Fit workspace (F)" onclick={() => app.controls?.fit()}>
    <Scan size={16} strokeWidth={1.5} aria-hidden="true" />
  </button>
</div>

<style>
  .zoom {
    position: absolute;
    right: var(--space-3);
    bottom: var(--space-3);
    z-index: 3;
    display: grid;
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    box-shadow: var(--shadow-raised);
    overflow: hidden;
  }
  .bd-btn {
    width: 32px;
    height: 30px;
    padding: 0;
    justify-content: center;
    border: 0;
    border-radius: 0;
    color: var(--ink-muted);
  }
  .bd-btn + .bd-btn {
    border-top: 1px solid var(--line);
  }
  .bd-btn:hover {
    color: var(--ink);
  }
  .bd-btn:focus-visible {
    outline-offset: -2px;
  }
</style>
