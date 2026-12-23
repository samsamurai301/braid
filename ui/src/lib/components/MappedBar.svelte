<script lang="ts">
  // Says what the Changes lens shows when it isn't the last 24 hours, and
  // goes back to them.
  import { app } from '../app.svelte.ts';
  import { formatCount } from '../format.ts';
  import { live, loadMapped, type Mapped } from '../map/mapped.ts';

  let { shown }: { shown: Mapped } = $props();

  const r = $derived(shown.request);
  const detail = $derived(shown.against ? `since it left ${shown.against}` : r.detail);
  const counted = $derived(`${formatCount(shown.files, 'file')}, ${formatCount(shown.lines, 'line')} changed`);
  const gone = $derived(
    shown.gone_count
      ? `${shown.gone.join('\n')}${shown.gone_count > shown.gone.length ? `\nand ${shown.gone_count - shown.gone.length} more` : ''}`
      : '',
  );

  // Files on disk keep changing: read those again, once per burst.
  let seen = '';
  $effect(() => {
    const now = `${app.rev}:${app.repoPulse.n}`;
    const of = shown;
    // Under the Repository view nobody sees it: read it on the way back.
    if (!live(of) || (seen && app.view === 'repo')) return;
    if (!seen) {
      seen = now;
      return;
    }
    if (seen === now) return;
    const timer = setTimeout(() => {
      seen = now;
      loadMapped(of.request).then(
        (m) => {
          if (app.mapped === of) app.mapped = m;
        },
        () => {
          // Still what it was; the next change tries again.
        },
      );
    }, 400);
    return () => clearTimeout(timer);
  });

  function back(): void {
    app.mapped = null;
    // The button goes with the bar: leave focus on the map.
    document.querySelector<HTMLElement>('.map')?.focus({ preventScroll: true });
  }
</script>

<section class="mapped" aria-label="Shown on the map">
  <p class="what" role="status" title="{r.name} {detail}">
    Showing <strong>{r.name}</strong>
    <span class="detail">{detail}</span>
  </p>
  <p class="count">
    {counted}{#if shown.gone_count}<span title={gone}>, {shown.gone_count} not on the map now</span>{/if}
  </p>
  <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => app.openRepo(r.repo, r.wt)}>Repository</button>
  <button class="bd-btn bd-btn--sm" onclick={back}>Back to the last 24 h</button>
</section>

<style>
  .mapped {
    position: absolute;
    top: var(--space-2);
    left: var(--space-2);
    right: var(--space-2);
    z-index: 4;
    height: 40px;
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: 0 var(--space-2) 0 var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    box-shadow: var(--shadow-raised);
    font: var(--body-sm);
    color: var(--ink);
  }
  p {
    margin: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .what {
    flex: 1;
    min-width: 0;
  }
  .detail,
  .count {
    color: var(--ink-muted);
  }
  .count {
    flex: 0 1 auto;
    min-width: 0;
  }
  .bd-btn {
    flex: none;
  }
</style>
