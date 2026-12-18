<script lang="ts">
  // Space on a commit: its message and numbers at a glance, without
  // leaving the list.
  import { ago } from '../../format.ts';
  import { failure } from '../api.ts';
  import { repo } from '../store.svelte.ts';
  import Linked from './Linked.svelte';
  import { plural, short } from '../text.ts';
  import type { CommitDetail } from '../types.ts';

  let { sha }: { sha: string } = $props();

  let d = $state.raw<CommitDetail | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const api = repo.api;
    const want = sha;
    if (!api) return;
    let gone = false;
    d = null;
    api
      .commit(want)
      .then((x) => {
        if (!gone) d = x;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  const added = $derived(d?.files.reduce((n, f) => n + (f.added ?? 0), 0) ?? 0);
  const removed = $derived(d?.files.reduce((n, f) => n + (f.removed ?? 0), 0) ?? 0);
</script>

<div class="ql" role="dialog" aria-label="Quick look at {short(sha)}">
  {#if error}
    <p class="faint">{error}</p>
  {:else if !d}
    <p class="faint">Loading…</p>
  {:else}
    <h3><Linked text={d.subject} /></h3>
    {#if d.body.trim()}<pre><Linked text={d.body.trim()} /></pre>{/if}
    <p class="meta">
      {d.author} · {ago(d.time)} · <span class="mono">{short(d.sha)}</span> · {plural(d.files.length, 'file')}
      <span class="bd-add">+{added}</span> <span class="bd-del">−{removed}</span>
    </p>
    {#if d.ai}
      <p class="meta"><span class="bd-auth bd-auth--ai" aria-hidden="true"></span> {plural(d.ai.ai_lines, 'line')} written by an agent</p>
    {/if}
    <p class="faint">Space or Escape closes this.</p>
  {/if}
</div>

<style>
  .ql {
    position: absolute;
    right: var(--space-4);
    top: var(--space-4);
    z-index: 15;
    width: min(440px, calc(100% - 2 * var(--space-4)));
    max-height: 60%;
    overflow: auto;
    padding: var(--space-4);
    background: var(--surface-raised);
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-pop);
  }
  h3 {
    margin: 0 0 var(--space-2);
    font: var(--heading);
  }
  pre {
    margin: 0 0 var(--space-2);
    font: var(--body-sm);
    white-space: pre-wrap;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1);
    margin: 0 0 var(--space-2);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .mono {
    font: var(--code-sm);
  }
  .faint {
    margin: 0;
    font: var(--body-sm);
    color: var(--ink-faint);
  }
</style>
