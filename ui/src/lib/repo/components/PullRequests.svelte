<script lang="ts">
  // Pull or merge requests for the repo, through the person's own gh or glab
  // (braidd runs it; Braid holds no accounts): a list with a state filter,
  // open in the browser, check out, and "Create pull request…".
  import ExternalLink from '@lucide/svelte/icons/external-link';
  import { ago } from '../../format.ts';
  import { failure } from '../api.ts';
  import { checkoutPullRequest, createPullRequest, forgeProblem, prWord } from '../extras.ts';
  import { listMove } from '../keys.ts';
  import { repo } from '../store.svelte.ts';
  import { plural } from '../text.ts';
  import type { PullRequest } from '../types.ts';

  type State = 'open' | 'closed' | 'merged' | 'all';
  let show = $state<State>('open');
  let prs = $state.raw<PullRequest[] | null>(null);
  let error = $state<string | null>(null);
  let at = $state(0);

  const problem = $derived(forgeProblem());
  const word = $derived(prWord());

  $effect(() => {
    const api = repo.api;
    const s = show;
    void repo.version;
    if (!api || problem) return;
    let gone = false;
    error = null;
    api
      .prs(s)
      .then((r) => {
        if (gone) return;
        prs = r.prs;
        if (at >= r.prs.length) at = 0;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  /** Only web addresses become links. */
  const safe = (u: string): string | undefined => (/^https?:\/\//i.test(u) ? u : undefined);

  function when(iso: string): string {
    const t = Date.parse(iso);
    return Number.isFinite(t) ? ago(t / 1000) : '';
  }

  function stateWord(p: PullRequest): string {
    if (p.draft) return 'Draft';
    const s = p.state.toLowerCase();
    return s === 'opened' ? 'Open' : s.charAt(0).toUpperCase() + s.slice(1);
  }

  function badge(p: PullRequest): string {
    const s = p.state.toLowerCase();
    if (p.draft) return '';
    if (s === 'merged') return 'bd-badge--ok';
    if (s === 'closed') return '';
    return 'bd-badge--accent';
  }

  function onKey(e: KeyboardEvent): void {
    const list = prs ?? [];
    const next = listMove(e.key, at, list.length);
    if (next !== null) {
      e.preventDefault();
      at = next;
      document.getElementById(`pr-${next}`)?.scrollIntoView({ block: 'nearest' });
      return;
    }
    const p = list[at];
    if (!p) return;
    if (e.key === 'Enter' && safe(p.url)) {
      e.preventDefault();
      window.open(p.url, '_blank', 'noopener');
    }
  }
</script>

<section class="prs" aria-label="{word === 'merge request' ? 'Merge' : 'Pull'} requests for {repo.repoName}">
  <header>
    <h2>{word === 'merge request' ? 'Merge requests' : 'Pull requests'}</h2>
    {#if !problem}
      <label>
        <span class="sr-only">Show</span>
        <select bind:value={show}>
          <option value="open">Open</option>
          <option value="merged">Merged</option>
          <option value="closed">Closed</option>
          <option value="all">All</option>
        </select>
      </label>
      <button class="bd-btn bd-btn--sm bd-btn--primary" onclick={() => createPullRequest()}>Create {word}…</button>
    {/if}
    <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (repo.mode = 'history')}>Back to commits</button>
  </header>

  {#if problem}
    <p class="msg">{problem}</p>
  {:else if error}
    <p class="msg" role="alert">{error}</p>
  {:else if !prs}
    <p class="msg">Asking {repo.forge?.cli ?? 'the forge'}…</p>
  {:else if !prs.length}
    <p class="msg">No {show === 'all' ? '' : `${show} `}{word}s.</p>
  {:else}
    <p class="sr-only" aria-live="polite">{plural(prs.length, word)}</p>
    <ul
      role="listbox"
      tabindex="0"
      aria-label="{word === 'merge request' ? 'Merge' : 'Pull'} requests"
      aria-activedescendant="pr-{at}"
      onkeydown={onKey}
    >
      {#each prs as p, i (p.number)}
        <li id="pr-{i}" role="option" aria-selected={i === at} class:cur={i === at} onclick={() => (at = i)} onkeydown={() => {}}>
          <div class="top">
            <span class="num">#{p.number}</span>
            <span class="title">{p.title}</span>
            <span class="bd-badge {badge(p)}">{stateWord(p)}</span>
          </div>
          <div class="meta">
            <span class="mono">{p.head} → {p.base}</span>
            <span>{p.author}</span>
            {#if p.updated}<span>updated {when(p.updated)}</span>{/if}
            {#if p.review}<span>{p.review.toLowerCase().replace(/_/g, ' ')}</span>{/if}
          </div>
          <div class="acts">
            <a class="bd-btn bd-btn--sm bd-btn--ghost" href={safe(p.url)} target="_blank" rel="noopener noreferrer" tabindex={i === at ? 0 : -1}>
              <ExternalLink size={16} strokeWidth={1.5} aria-hidden="true" />
              Open in browser
            </a>
            <button class="bd-btn bd-btn--sm" tabindex={i === at ? 0 : -1} onclick={() => checkoutPullRequest(p.number)}>Check out #{p.number}</button>
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .prs {
    display: flex;
    flex-direction: column;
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
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    min-height: 28px;
    padding: 0 var(--space-2);
  }
  .msg {
    margin: 0;
    padding: var(--space-4);
    color: var(--ink-muted);
    font: var(--body-sm);
  }
  ul {
    flex: 1;
    min-height: 0;
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    outline: none;
  }
  ul:focus-visible li.cur {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: -2px;
  }
  li {
    display: grid;
    gap: var(--space-1);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--line);
    font: var(--body-sm);
    cursor: default;
  }
  li.cur {
    background: var(--accent-soft);
  }
  .top {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
  }
  .num {
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .title {
    flex: 1;
    font-weight: 600;
    min-width: 0;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    color: var(--ink-muted);
  }
  .mono {
    font: var(--code-sm);
  }
  .acts {
    display: flex;
    gap: var(--space-2);
  }
</style>
