<script lang="ts">
  // Repository statistics: commits by author, weekday, hour and month, with
  // the commits that carry agent lines hatched (authorship is colour plus
  // pattern). Every chart says its numbers to screen readers. Commits with
  // no agent record aren't called human: they're "other commits".
  import { failure } from '../api.ts';
  import { repo } from '../store.svelte.ts';
  import { aiShare, busiest, hourLabel, level, monthLabel, share, topAuthors, WEEKDAYS } from '../stats.ts';
  import { dateTime, plural } from '../text.ts';
  import type { Stats } from '../types.ts';

  let days = $state<number | null>(365);
  let stats = $state.raw<Stats | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);

  $effect(() => {
    const api = repo.api;
    const d = days;
    if (!api) return;
    let gone = false;
    loading = true;
    error = null;
    api
      .stats(d)
      .then((s) => {
        if (!gone) stats = s;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      })
      .finally(() => {
        if (!gone) loading = false;
      });
    return () => {
      gone = true;
    };
  });

  const authors = $derived(stats ? topAuthors(stats) : []);
  const authorMax = $derived(Math.max(1, ...authors.map((a) => a.commits)));
  const dayMax = $derived(Math.max(1, ...(stats?.weekdays ?? [])));
  const hourMax = $derived(Math.max(1, ...(stats?.hours ?? [])));
  const monthMax = $derived(Math.max(1, ...(stats?.months.map((m) => m.commits) ?? [])));

  const RANGES: { value: number | null; label: string }[] = [
    { value: 30, label: 'Last 30 days' },
    { value: 90, label: 'Last 90 days' },
    { value: 365, label: 'Last year' },
    { value: null, label: 'All history' },
  ];
</script>

<section class="stats" aria-label="Statistics for {repo.repoName}">
  <header>
    <h2>Statistics</h2>
    <label class="range">
      <span class="sr-only">Time range</span>
      <select value={String(days)} onchange={(e) => (days = e.currentTarget.value === 'null' ? null : Number(e.currentTarget.value))}>
        {#each RANGES as r (String(r.value))}<option value={String(r.value)}>{r.label}</option>{/each}
      </select>
    </label>
    <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (repo.mode = 'history')}>Back to commits</button>
  </header>

  <div class="scroll">
    {#if error}
      <p class="msg" role="alert">{error}</p>
    {:else if !stats}
      <p class="msg">{loading ? 'Counting commits…' : ''}</p>
    {:else if !stats.commits}
      <p class="msg">No commits in this range.</p>
    {:else}
      <p class="summary">
        <span class="big" data-testid="stats-commits">{new Intl.NumberFormat('en').format(stats.commits)}</span>
        {stats.commits === 1 ? 'commit' : 'commits'} by {plural(stats.authors.length, 'author')}{#if stats.first && stats.last}, from {dateTime(stats.first)} to {dateTime(stats.last)}{/if}.
        <span class="ai"><span class="bd-auth bd-auth--ai" aria-hidden="true"></span> {aiShare(stats)}% carry lines an agent wrote ({plural(stats.ai_commits, 'commit')}).</span>
        {#if busiest(stats)}<span class="when">{busiest(stats)}</span>{/if}
      </p>

      <div class="grid">
        <section class="card" aria-labelledby="st-authors">
          <h3 id="st-authors">By author</h3>
          <ol class="hbars">
            {#each authors as a (a.name)}
              <li>
                <span class="name" class:others={a.others} title={a.name}>{a.name}</span>
                <span class="track"><span class="fill lens-{level(a.commits, authorMax)}" style:width="{share(a.commits, authorMax) * 100}%"></span></span>
                <span class="n">{a.commits}</span>
              </li>
            {/each}
          </ol>
        </section>

        <section class="card" aria-labelledby="st-days">
          <h3 id="st-days">By weekday</h3>
          <div
            class="vbars seven"
            role="img"
            aria-label="Commits by weekday: {WEEKDAYS.map((d, i) => `${d} ${stats?.weekdays[i] ?? 0}`).join(', ')}"
          >
            {#each stats.weekdays as n, i (i)}
              <span class="col" title="{WEEKDAYS[i]}: {plural(n, 'commit')}">
                <span class="fill lens-{level(n, dayMax)}" style:height="{share(n, dayMax) * 100}%"></span>
              </span>
            {/each}
          </div>
          <div class="axis seven" aria-hidden="true">{#each WEEKDAYS as d (d)}<span>{d.slice(0, 2)}</span>{/each}</div>
        </section>

        <section class="card" aria-labelledby="st-hours">
          <h3 id="st-hours">By hour, author’s local time</h3>
          <div
            class="vbars hours"
            role="img"
            aria-label="Commits by hour: {stats.hours.map((n, h) => `${hourLabel(h)} ${n}`).join(', ')}"
          >
            {#each stats.hours as n, h (h)}
              <span class="col" title="{hourLabel(h)}: {plural(n, 'commit')}">
                <span class="fill lens-{level(n, hourMax)}" style:height="{share(n, hourMax) * 100}%"></span>
              </span>
            {/each}
          </div>
          <div class="axis hours" aria-hidden="true">{#each stats.hours as _, h (h)}<span>{h % 6 === 0 ? String(h).padStart(2, '0') : ''}</span>{/each}</div>
        </section>

        <section class="card wide" aria-labelledby="st-months">
          <h3 id="st-months">By month</h3>
          <div class="bd-authkey key">
            <span><i class="swatch lens-4" aria-hidden="true"></i> Commits</span>
            <span><i class="bd-auth bd-auth--ai" aria-hidden="true"></i> With lines an agent wrote</span>
          </div>
          <div
            class="vbars months"
            role="img"
            aria-label="Commits by month: {stats.months.map((m) => `${monthLabel(m.month)} ${m.commits}, ${m.ai} with agent lines`).join('; ')}"
            style:grid-template-columns="repeat({stats.months.length}, minmax(4px, 1fr))"
          >
            {#each stats.months as m (m.month)}
              <span class="col" title="{monthLabel(m.month)}: {plural(m.commits, 'commit')}, {m.ai} with agent lines">
                <span class="fill lens-4" style:height="{share(m.commits, monthMax) * 100}%">
                  {#if m.ai}<span class="bd-auth bd-auth--ai ai-part" style:height="{(m.ai / m.commits) * 100}%"></span>{/if}
                </span>
              </span>
            {/each}
          </div>
          {#if stats.months.length}
            <div class="axis ends" aria-hidden="true">
              <span>{monthLabel(stats.months[0]?.month ?? '')}</span>
              <span>{monthLabel(stats.months[stats.months.length - 1]?.month ?? '')}</span>
            </div>
          {/if}
        </section>
      </div>
    {/if}
  </div>
</section>

<style>
  .stats {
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
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    min-height: 28px;
    padding: 0 var(--space-2);
  }
  .scroll {
    overflow: auto;
    padding: var(--space-4);
  }
  .msg {
    color: var(--ink-muted);
    font: var(--body-sm);
    margin: 0;
  }
  .summary {
    margin: 0 0 var(--space-4);
    font: var(--body);
    color: var(--ink);
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--space-1) var(--space-3);
  }
  .big {
    font: var(--display);
  }
  .ai,
  .when {
    color: var(--ink-muted);
    font: var(--body-sm);
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(280px, 1fr));
    gap: var(--space-4);
  }
  .card {
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    padding: var(--space-3) var(--space-4);
    background: var(--surface);
    min-width: 0;
  }
  .card.wide {
    grid-column: 1 / -1;
  }
  h3 {
    margin: 0 0 var(--space-3);
    font: var(--label);
    color: var(--ink-muted);
  }
  .hbars {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-1);
  }
  .hbars li {
    display: grid;
    grid-template-columns: minmax(0, 140px) minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--space-2);
    font: var(--body-sm);
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .name.others {
    color: var(--ink-muted);
  }
  .track {
    height: 10px;
    background: var(--surface-sunken);
    border-radius: var(--radius-sm);
    overflow: hidden;
  }
  .hbars .fill {
    display: block;
    height: 100%;
  }
  .n {
    font: var(--code-sm);
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
  }
  .vbars {
    display: grid;
    align-items: end;
    gap: 2px;
    height: 120px;
    border-bottom: 1px solid var(--line-strong);
  }
  .vbars.seven,
  .axis.seven {
    grid-template-columns: repeat(7, 1fr);
  }
  .vbars.hours,
  .axis.hours {
    grid-template-columns: repeat(24, 1fr);
  }
  .col {
    display: flex;
    align-items: flex-end;
    height: 100%;
  }
  .vbars .fill {
    position: relative;
    display: flex;
    align-items: flex-end;
    width: 100%;
    border-radius: var(--radius-sm) var(--radius-sm) 0 0;
    overflow: hidden;
  }
  .ai-part {
    display: block;
    width: 100%;
    border-radius: 0;
  }
  .axis {
    display: grid;
    margin-top: var(--space-1);
    font: var(--code-sm);
    color: var(--ink-faint);
    text-align: center;
  }
  .axis.ends {
    display: flex;
    justify-content: space-between;
  }
  .key {
    margin-bottom: var(--space-2);
  }
  .swatch {
    display: inline-block;
    width: 14px;
    height: 14px;
    border-radius: var(--radius-sm);
  }
  .lens-0 {
    background: transparent;
  }
  .lens-1 {
    background: var(--lens-1);
  }
  .lens-2 {
    background: var(--lens-2);
  }
  .lens-3 {
    background: var(--lens-3);
  }
  .lens-4 {
    background: var(--lens-4);
  }
  .lens-5 {
    background: var(--lens-5);
  }
</style>
