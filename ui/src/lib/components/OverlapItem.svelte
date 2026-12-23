<script lang="ts">
  // One pair of checkouts, or two agents in one folder, changing the same
  // code: who, which file, which lines, and what that means. Dismissing it
  // tells nobody anything; it comes back if it gets worse.
  import GitMerge from '@lucide/svelte/icons/git-merge';
  import { ApiError } from '../api.ts';
  import { app } from '../app.svelte.ts';
  import { formatCount } from '../format.ts';
  import { LEVEL, MEANING, meetWords, overlapWords, tone } from '../observe.ts';
  import type { Overlap } from '../types.ts';

  let { overlap: o, ongone }: { overlap: Overlap; ongone?: () => void } = $props();

  let open = $state(false);
  let error = $state<string | null>(null);

  const words = $derived(overlapWords(o, app.sessions));
  const badge = $derived(tone(o.level));
  /** Per file, when there's more to say than the sentence does. */
  const detailed = $derived(o.count > 1 || (o.files[0] && meetWords(o, o.files[0]).includes(' in ')));

  async function dismiss(): Promise<void> {
    error = null;
    try {
      await app.dismissOverlap(o.id, o.dismissed);
      ongone?.();
    } catch (e) {
      error = e instanceof ApiError ? e.message : 'Can’t reach braidd. Is it running?';
    }
  }
</script>

<li class="bd-inbox item" class:picked={app.overlap === o.id} data-overlap={o.id}>
  <span class="bd-agent {badge === 'crit' ? 'bd-agent--conflict' : 'bd-agent--shared'}" aria-hidden="true">
    <GitMerge size={16} strokeWidth={1.5} />
  </span>
  <div class="what">
    <span class="bd-badge {badge ? `bd-badge--${badge}` : ''}">{LEVEL[o.level]}</span>
    <strong>{words.who} <code>{words.path}</code>{words.rest}</strong>
  </div>
  <span class="bd-ctx">{o.repo_name}</span>
  <p class="means">{MEANING[o.level]}</p>
  {#if open}
    <ul class="files" id="files-{o.id}">
      {#each o.files.slice(0, 12) as f (f.path)}
        <li>
          <code>{f.path}</code>
          <span>{LEVEL[f.level]} · {meetWords(o, f)}</span>
        </li>
      {/each}
      {#if o.count > 12}<li><span>and {formatCount(o.count - 12, 'more file')}</span></li>{/if}
    </ul>
  {/if}
  <div class="bd-actions">
    <button class="bd-btn bd-btn--sm" onclick={() => app.showOverlap(o)}>Show on map</button>
    {#if detailed}
      <button
        class="bd-btn bd-btn--ghost bd-btn--sm"
        aria-expanded={open}
        aria-controls={open ? `files-${o.id}` : undefined}
        onclick={() => (open = !open)}>{open ? 'Hide files' : o.count > 1 ? 'Show files' : 'Show lines'}</button
      >
    {/if}
    <button
      class="bd-btn bd-btn--ghost bd-btn--sm"
      title={o.dismissed ? undefined : 'It comes back if it gets worse'}
      onclick={dismiss}>{o.dismissed ? 'Bring back' : 'Dismiss'}</button
    >
  </div>
  {#if error}<p class="means" role="alert">{error}</p>{/if}
</li>

<style>
  .item {
    width: auto;
  }
  .item.picked {
    background: var(--accent-soft);
  }
  .item > .bd-agent {
    grid-row: span 6;
  }
  .bd-agent--shared {
    box-shadow: 0 0 0 var(--stroke-strong) var(--warn);
  }
  .item > :not(.bd-agent) {
    grid-column: 2;
  }
  .what {
    display: grid;
    gap: var(--space-1);
    justify-items: start;
  }
  strong {
    overflow-wrap: anywhere;
  }
  code {
    font: var(--code-sm);
    color: var(--ink);
  }
  .means {
    margin: 0;
    color: var(--ink-muted);
  }
  .files {
    list-style: none;
    margin: var(--space-1) 0 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .files li {
    display: grid;
    overflow-wrap: anywhere;
  }
  .files span {
    color: var(--ink-muted);
  }
  .bd-actions {
    flex-wrap: wrap;
  }
  .bd-btn:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
</style>
