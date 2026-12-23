<script lang="ts">
  // One column per day on one scale, in one hue. When a part is picked,
  // the whole steps back and the part shows inside it. Colours never name
  // a series here: every hue the design system has already means something.
  import { niceMax } from '../observe.ts';

  let {
    title,
    whole,
    part = null,
    at,
    format,
    height = 72,
  }: {
    title: string;
    whole: number[];
    part?: number[] | null;
    /** The day being read. */
    at: number;
    format: (n: number) => string;
    height?: number;
  } = $props();

  const top = $derived(niceMax(Math.max(...whole, 0)));
  const share = (n: number): string => `${(n / top) * 100}%`;
</script>

<div class="chart">
  <div class="head"><span>{title}</span><span class="top">{format(top)}</span></div>
  <div class="plot" style:height="{height}px">
    {#each whole as v, i (i)}
      <div class="slot" class:at={i === at} data-day={i}>
        {#if v > 0}
          <div class="bar" class:back={part} style:height={share(v)}>
            {#if part && (part[i] ?? 0) > 0}<div class="part" style:height="{((part[i] ?? 0) / v) * 100}%"></div>{/if}
          </div>
        {/if}
      </div>
    {/each}
  </div>
</div>

<style>
  .chart {
    display: grid;
    gap: var(--space-1);
  }
  .head {
    display: flex;
    justify-content: space-between;
    font: 400 var(--label-size) / var(--label-line) var(--font-sans);
    color: var(--ink-muted);
  }
  .top {
    font: var(--code-sm);
    font-variant-numeric: tabular-nums;
  }
  .plot {
    display: flex;
    align-items: stretch;
    border-top: 1px solid var(--line);
    border-bottom: 1px solid var(--line-strong);
  }
  /* The whole slot answers the pointer, not only the painted column. */
  .slot {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    align-items: flex-end;
    justify-content: center;
    padding: 0 1px;
  }
  .slot.at {
    background: var(--surface-sunken);
  }
  .bar {
    position: relative;
    width: 100%;
    max-width: 24px;
    min-height: 2px;
    border-radius: 3px 3px 0 0;
    background: var(--lens-4);
    overflow: hidden;
  }
  .bar.back {
    background: var(--lens-2);
  }
  .part {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    min-height: 2px;
    background: var(--lens-5);
  }
  @media (forced-colors: active) {
    .bar {
      background: CanvasText;
    }
    .bar.back {
      background: GrayText;
    }
    .part {
      background: Highlight;
    }
  }
</style>
