<script lang="ts">
  import Info from '@lucide/svelte/icons/info';
  import { app } from '../app.svelte.ts';
  import { formatCount } from '../format.ts';
  import { AUTHORSHIP, CHANGE_STEPS, LENSES, percent } from '../map/lens.ts';
  import { HEAT_AGES } from '../observe.ts';

  let open = $state(false);
  const lens = $derived(LENSES.find((l) => l.id === app.lens) ?? LENSES[0]);
  const shown = $derived(app.shownChange);
  const last = CHANGE_STEPS[CHANGE_STEPS.length - 1];
  /** Oldest first, so it runs light to dark like the lens itself. */
  const ages = [...HEAT_AGES].reverse();
  const quiet = $derived.by(() => {
    void app.heatRev;
    return app.heat.size === 0;
  });
  const root = $derived.by(() => {
    void app.rev;
    return app.graph.get(app.graph.root) ?? null;
  });
</script>

<div class="legend" role="group" aria-label="Legend">
  {#if open && lens}
    <p id="measured" class="measured">
      {shown
        ? `Lines added plus removed in ${shown.request.name}. Folders and repos add up what they hold. A changed file without lines, like an image, takes the lightest colour.`
        : lens.measured}{app.lens === 'changes' ? ' Plain regions had no change.' : ''}
    </p>
  {/if}
  <div class="row">
    {#if app.lens === 'ai'}
      <div class="bd-authkey key">
        {#each AUTHORSHIP as a (a.kind)}
          <span title={a.title}><i class="bd-auth bd-auth--{a.kind}"></i>{a.label}</span>
        {/each}
        {#if root && root.lines > 0}
          <span class="what">
            {#if root.ai + root.mixed + root.human === 0}
              No evidence yet for any of {formatCount(root.lines, 'line')}
            {:else}
              Agents wrote {percent(root.ai, root.lines)}% of {formatCount(root.lines, 'line')}
            {/if}
          </span>
        {/if}
      </div>
    {:else if app.lens === 'agents'}
      <div class="bd-legend">
        {#if quiet}
          <span class="what">No agent has written here in the last 24 hours</span>
        {:else}
          <span class="tick">{ages[0]?.label}</span>
          {#each ages as a, i (a.label)}
            <i class="bd-l{i + 1}" title="In the last {a.label}"></i>
          {/each}
          <span class="tick">{ages[ages.length - 1]?.label}</span>
          <span class="what">{lens?.legend}</span>
        {/if}
      </div>
    {:else}
      <div class="bd-legend">
        <span class="tick">{CHANGE_STEPS[0]}</span>
        {#each CHANGE_STEPS as step, i (step)}
          <i class="bd-l{i + 1}" title="{step}+ lines"></i>
        {/each}
        <span class="tick">{last}+</span>
        <span class="what">{shown ? `lines changed in ${shown.request.name}` : lens?.legend}</span>
      </div>
    {/if}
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
    max-width: min(480px, calc(100% - 96px));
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
  .key {
    gap: 2px var(--space-3);
  }
  .key .bd-auth {
    margin-right: var(--space-1);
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
