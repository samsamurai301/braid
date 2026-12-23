<script lang="ts">
  // One file's history, across renames: the commits that touched it, and
  // the file's diff in the one picked.
  import { ago } from '../../format.ts';
  import { resetFile } from '../actions.ts';
  import { failure } from '../api.ts';
  import { listMove } from '../keys.ts';
  import { showBlame } from '../menus.ts';
  import { repo } from '../store.svelte.ts';
  import { plural, short, spotText } from '../text.ts';
  import type { DiffFile, History } from '../types.ts';
  import DiffPane from './DiffPane.svelte';

  let { path }: { path: string } = $props();

  let history = $state.raw<History | null>(null);
  let error = $state<string | null>(null);
  let at = $state(0);
  let shown = $state.raw<{ file: DiffFile | null } | null>(null);
  let diffError = $state<string | null>(null);
  let full = $state(false);

  const entry = $derived(history?.commits[at] ?? null);

  $effect(() => {
    const api = repo.api;
    const p = path;
    const lines = repo.lines;
    // Lines counted on disk or as staged stay the ones picked: editing the
    // file since doesn't change which commits they came from.
    if (!lines || (lines.rev !== 'WORK' && lines.rev !== 'INDEX')) void repo.version;
    if (!api) return;
    let gone = false;
    error = null;
    api
      .history(p, 300, lines)
      .then((h) => {
        if (gone) return;
        history = h;
        if (at >= h.commits.length) at = 0;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });

  $effect(() => {
    const api = repo.api;
    const e = entry;
    // The next older entry has the path before a rename.
    const older = history?.commits[at + 1]?.path;
    const q = { orig: older && older !== e?.path ? older : null, ws: repo.ws, context: repo.context, full };
    if (!api || !e) {
      shown = null;
      return;
    }
    let gone = false;
    diffError = null;
    api
      .diff({ from: 'commit', sha: e.sha, path: e.path, ...q })
      .then((d) => {
        if (!gone) shown = { file: d.files.find((f) => f.path === e.path) ?? d.files[0] ?? null };
      })
      .catch((x: unknown) => {
        if (!gone) diffError = failure(x).message;
      });
    return () => {
      gone = true;
    };
  });

  function onKey(e: KeyboardEvent): void {
    const next = listMove(e.key, at, history?.commits.length ?? 0);
    if (next === null) return;
    e.preventDefault();
    at = next;
    full = false;
    document.getElementById(`fh-${next}`)?.scrollIntoView({ block: 'nearest' });
  }
</script>

<section class="fh" aria-label={repo.lines ? `History of ${spotText(repo.lines)} of ${path}` : `History of ${path}`}>
  <header>
    {#if repo.lines}
      <h2>History of {spotText(repo.lines)} of <span class="mono">{path}</span></h2>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (repo.lines = null)}>Whole file</button>
    {:else}
      <h2>History of <span class="mono">{path}</span></h2>
    {/if}
    {#if history}<span class="n">{plural(history.commits.length, 'commit')}</span>{/if}
    <button class="bd-btn bd-btn--sm" onclick={() => showBlame(path, null)}>Blame</button>
    <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (repo.mode = 'history')}>Back to commits</button>
  </header>
  {#if error}
    <p class="msg" role="alert">{error}</p>
  {:else if !history}
    <p class="msg">Loading…</p>
  {:else}
    <div class="split">
      <ul role="listbox" aria-label="Commits that changed {path}" tabindex="0" aria-activedescendant="fh-{at}" onkeydown={onKey}>
        {#each history.commits as c, i (c.sha)}
          <li
            id="fh-{i}"
            role="option"
            tabindex="-1"
            aria-selected={i === at}
            class:sel={i === at}
            onclick={() => {
              at = i;
              full = false;
            }}
            onkeydown={() => {}}
          >
            <span class="subject">{c.subject}</span>
            <span class="meta">
              <span class="mono">{short(c.sha)}</span> · {c.author} · {ago(c.time)}{#if c.path !== path}{' '}· as <span class="mono">{c.path}</span>{/if}
            </span>
          </li>
        {:else}
          <li class="none" role="presentation">
            {repo.lines ? 'No commit has these lines yet: they’re only in your local changes.' : 'No commits touch this file.'}
          </li>
        {/each}
      </ul>
      <div class="right">
        {#if entry}
          <div class="acts">
            <button class="bd-btn bd-btn--sm" onclick={() => repo.showCommit(entry.sha)}>Show the commit</button>
            <button class="bd-btn bd-btn--sm" onclick={() => showBlame(entry.path, entry.sha)}>Blame at {short(entry.sha)}</button>
            <button class="bd-btn bd-btn--sm bd-btn--ghost danger" onclick={() => resetFile(entry.path, entry.sha)}>
              Reset the file to {short(entry.sha)}
            </button>
          </div>
        {/if}
        {#if entry}
          <DiffPane {shown} error={diffError} oldRev={entry.parents[0] ?? null} newRev={entry.sha} onLoadAll={() => (full = true)} />
        {/if}
      </div>
    </div>
  {/if}
</section>

<style>
  .fh {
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
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mono {
    font: var(--code-sm);
  }
  h2 .mono {
    font: var(--code);
  }
  .n {
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .split {
    display: grid;
    grid-template-columns: minmax(220px, 340px) minmax(0, 1fr);
    min-height: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    border-right: 1px solid var(--line);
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
    cursor: default;
  }
  li[role='option']:hover {
    background: var(--surface-sunken);
  }
  li.sel {
    background: var(--accent-soft);
  }
  .subject {
    font: var(--body-sm);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    font: var(--body-sm);
    color: var(--ink-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .right {
    display: flex;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--line);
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
