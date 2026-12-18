<script lang="ts">
  // The reflog: where HEAD (or a branch) has been, so lost commits can be
  // found and brought back.
  import { ago } from '../../format.ts';
  import { checkoutCommit, newBranch, reset } from '../actions.ts';
  import { failure } from '../api.ts';
  import { listMove } from '../keys.ts';
  import { repo } from '../store.svelte.ts';
  import { dateTime, short } from '../text.ts';
  import type { Reflog } from '../types.ts';
  import CommitDetails from './CommitDetails.svelte';

  let ref = $state('HEAD');
  let log = $state.raw<Reflog | null>(null);
  let error = $state<string | null>(null);
  let at = $state(0);

  const entry = $derived(log?.entries[at] ?? null);

  $effect(() => {
    const api = repo.api;
    const r = ref;
    void repo.version;
    if (!api) return;
    let gone = false;
    error = null;
    api
      .reflog(r)
      .then((l) => {
        if (gone) return;
        log = l;
        if (at >= l.entries.length) at = 0;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  function onKey(e: KeyboardEvent): void {
    const next = listMove(e.key, at, log?.entries.length ?? 0);
    if (next === null) return;
    e.preventDefault();
    at = next;
    document.getElementById(`rl-${next}`)?.scrollIntoView({ block: 'nearest' });
  }
</script>

<section class="reflog" aria-label="Reflog">
  <header>
    <h2>Reflog</h2>
    <label>
      <span class="sr-only">Of</span>
      <select bind:value={ref}>
        <option value="HEAD">HEAD</option>
        {#each repo.refs?.branches ?? [] as b (b.name)}<option value={b.name}>{b.name}</option>{/each}
      </select>
    </label>
    <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (repo.mode = 'history')}>Back to commits</button>
  </header>
  {#if error}
    <p class="msg" role="alert">{error}</p>
  {:else if !log}
    <p class="msg">Loading…</p>
  {:else}
    <div class="split">
      <div class="left">
        <ul role="listbox" aria-label="Reflog of {ref}" tabindex="0" aria-activedescendant="rl-{at}" onkeydown={onKey}>
          {#each log.entries as e, i (e.selector)}
            <li
              id="rl-{i}"
              role="option"
              tabindex="-1"
              aria-selected={i === at}
              class:sel={i === at}
              onclick={() => (at = i)}
              onkeydown={() => {}}
            >
              <span class="top"><span class="mono">{e.selector}</span> <span class="action">{e.action}</span></span>
              <span class="message">{e.message}</span>
              <span class="meta"><span class="mono">{short(e.sha)}</span> · <span title={dateTime(e.time)}>{ago(e.time)}</span></span>
            </li>
          {:else}
            <li class="none" role="presentation">The reflog is empty.</li>
          {/each}
        </ul>
        {#if entry}
          <div class="acts">
            <button class="bd-btn bd-btn--sm" onclick={() => newBranch(entry.sha)}>New branch here</button>
            <button class="bd-btn bd-btn--sm" onclick={() => checkoutCommit(entry.sha)}>Check out</button>
            <button class="bd-btn bd-btn--sm bd-btn--ghost danger" onclick={() => reset(entry.sha)}>Reset to here</button>
          </div>
        {/if}
      </div>
      {#if entry}
        {#key entry.sha}<CommitDetails sha={entry.sha} />{/key}
      {/if}
    </div>
  {/if}
</section>

<style>
  .reflog {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    min-height: 0;
    min-width: 0;
    background: var(--surface-raised);
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    flex: 1;
    margin: 0;
    font: var(--heading);
  }
  select {
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    height: 26px;
  }
  .split {
    display: grid;
    grid-template-columns: minmax(240px, 360px) minmax(0, 1fr);
    min-height: 0;
  }
  .left {
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto;
    min-height: 0;
    border-right: 1px solid var(--line);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    outline: none;
  }
  ul:focus-visible li.sel {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  li {
    display: grid;
    gap: 2px;
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--line);
    font: var(--body-sm);
    cursor: default;
  }
  li[role='option']:hover {
    background: var(--surface-sunken);
  }
  li.sel {
    background: var(--accent-soft);
  }
  .mono {
    font: var(--code-sm);
  }
  .action {
    font: var(--label);
    color: var(--ink-muted);
  }
  .message {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    color: var(--ink-muted);
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-top: 1px solid var(--line);
  }
  .danger {
    color: var(--crit);
  }
  .none,
  .msg {
    margin: var(--space-4);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
</style>
