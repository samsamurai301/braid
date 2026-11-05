<script lang="ts">
  import Info from '@lucide/svelte/icons/info';
  import { app } from '../app.svelte.ts';
  import { CHANGE_STEPS, LENSES } from '../map/lens.ts';

  let open = $state(false);
  const lens = $derived(LENSES.find((l) => l.id === app.lens) ?? LENSES[0]);
  const last = CHANGE_STEPS[CHANGE_STEPS.length - 1];
</script>

<div class="legend" role="group" aria-label="Legend">
  {#if open && lens}
    <p id="measured" class="measured">{lens.measured} Plain regions had no change.</p>
  {/if}
  <div class="row">
    <div class="bd-legend">
      <span class="tick">{CHANGE_STEPS[0]}</span>
      {#each CHANGE_STEPS as step, i (step)}
        <i class="bd-l{i + 1}" title="{step}+ lines"></i>
      {/each}
      <span class="tick">{last}+</span>
      <span class="what">{lens?.legend}</span>
    </div>
    <button
      class="info"
      aria-label="How it's measured"
      aria-expanded={open}
      aria-controls="measured"
      onclick={() => (open = !open)}
    >
      <Info size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>
  </div>
</div>

<style>
  .legend {
    position: absolute;
    left: var(--space-3);
    bottom: var(--space-3);
    z-index: 3;
    max-width: min(420px, calc(100% - 96px));
    display: grid;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-1) var(--space-1) var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    box-shadow: var(--shadow-raised);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .bd-legend {
    flex-wrap: wrap;
    row-gap: 2px;
  }
  .bd-legend i {
    border-radius: 2px;
    box-shadow: inset 0 0 0 1px var(--line-strong);
  }
  .tick {
    font: var(--code-sm);
    font-variant-numeric: tabular-nums;
  }
  .what {
    color: var(--ink);
  }
  .info {
    flex: none;
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--ink-muted);
    cursor: pointer;
  }
  .info:hover,
  .info[aria-expanded='true'] {
    background: var(--surface-sunken);
    color: var(--ink);
  }
  .info:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
  .measured {
    margin: var(--space-2) var(--space-2) 0 0;
    font: var(--body-sm);
    color: var(--ink-muted);
    max-width: 52ch;
  }
</style>
