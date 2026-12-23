<script lang="ts">
  // What this workspace's agents used, day by day, and what came of it.
  // Tokens are what the agents reported; money is an estimate at list
  // price, and says so wherever it shows.
  import { onMount } from 'svelte';
  import { duration, title } from '../agents.ts';
  import { ApiError } from '../api.ts';
  import { app } from '../app.svelte.ts';
  import { formatCount, formatNumber } from '../format.ts';
  import {
    dayStarts,
    loadUsage,
    measured,
    money,
    plusMinus,
    spent,
    spentInFull,
    split,
    sum,
    tokens,
    type Measure,
    type Overview,
    type Split,
  } from '../observe.ts';
  import DayColumns from './DayColumns.svelte';

  type Days = 1 | 7 | 30;
  const RANGES: { days: Days; label: string }[] = [
    { days: 1, label: 'Today' },
    { days: 7, label: '7 days' },
    { days: 30, label: '30 days' },
  ];
  const SPLITS: { id: Split; label: string }[] = [
    { id: 'model', label: 'Model' },
    { id: 'repo', label: 'Repo' },
    { id: 'agent', label: 'Agent' },
  ];

  let days = $state<Days>(7);
  let by = $state<Split>('model');
  let want = $state<Measure>('cost');
  let data = $state.raw<Overview | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(true);
  let table = $state(false);
  /** The row whose part the columns show. */
  let picked = $state<string | null>(null);
  /** The day being read; the last one until the pointer or arrows say. */
  let day = $state<number | null>(null);
  let gone = false;
  let asked = 0;

  async function load(): Promise<void> {
    const ws = app.ws;
    if (!ws) return;
    const mine = ++asked;
    loading = true;
    try {
      const r = await loadUsage(ws, dayStarts(days));
      if (gone || mine !== asked) return;
      if (data?.days.length !== r.days.length) day = null;
      data = r;
      error = null;
    } catch (e) {
      if (!gone && mine === asked) error = e instanceof ApiError ? e.message : 'Can’t reach braidd. Is it running?';
    } finally {
      if (mine === asked) loading = false;
    }
  }

  $effect(() => {
    void app.ws;
    void days;
    void load();
  });

  onMount(() => {
    // Agents may be working while you look; so may midnight.
    const t = setInterval(() => void load(), 30_000);
    return () => {
      gone = true;
      clearInterval(t);
    };
  });

  const total = $derived(data ? sum(data.days.flatMap((d) => d.by.map((s) => s.usage))) : null);
  /** Without any known price the columns can only show tokens. */
  const measure = $derived<Measure>(total && total.cost === null ? 'output' : want);
  const series = $derived(data ? split(data.days, by, measure) : []);
  const most = $derived(Math.max(...series.map((s) => measured(s.usage, measure)), 0));
  const chosen = $derived(series.find((s) => s.key === picked) ?? null);
  const perDay = $derived(data?.days.map((d) => sum(d.by.map((s) => s.usage))) ?? []);
  const lines = $derived(data?.days.map((d) => d.lines + d.mixed) ?? []);
  const commits = $derived(data?.days.reduce((n, d) => n + d.commits, 0) ?? 0);
  const written = $derived(lines.reduce((n, l) => n + l, 0));
  const at = $derived(Math.min(day ?? Infinity, (data?.days.length ?? 1) - 1));

  const amount = (n: number): string => (measure === 'cost' ? money(n) : tokens(n));
  /** Axis words: whole dollars once they're whole. */
  const axis = (n: number): string => (measure === 'cost' && n >= 1_000_000 && n % 1_000_000 === 0 ? `$${formatNumber(n / 1_000_000)}` : amount(n));

  const date = (ms: number, long = false): string =>
    new Date(ms).toLocaleDateString('en', { weekday: long ? 'long' : 'short', day: 'numeric', month: long ? 'long' : 'short' });

  /** "Tue 22 Dec": what the day came to, in words. */
  function dayWords(i: number, long = false): string {
    const d = data?.days[i];
    const u = perDay[i];
    if (!d || !u) return '';
    const parts = u.requests ? [spent(u), `${tokens(u.output)} tokens written`].filter((x, k, l) => l.indexOf(x) === k) : ['no usage'];
    if (chosen && u.requests) parts.push(`${amount(chosen.days[i] ?? 0)} of it ${chosen.label}`);
    if (d.commits) parts.push(`${formatNumber(d.lines + d.mixed)} lines in ${formatCount(d.commits, 'commit')}`);
    return `${date(d.start, long)}: ${parts.join(', ')}`;
  }

  function scrub(e: PointerEvent): void {
    const slot = (e.target as HTMLElement).closest<HTMLElement>('[data-day]');
    if (slot) day = Number(slot.dataset.day);
  }

  function dayKey(e: KeyboardEvent): void {
    const last = (data?.days.length ?? 1) - 1;
    const to: Record<string, number> = {
      ArrowLeft: at - 1, ArrowDown: at - 1, ArrowRight: at + 1, ArrowUp: at + 1, PageDown: at - 7, PageUp: at + 7, Home: 0, End: last,
    };
    const next = to[e.key];
    if (next === undefined) return;
    e.preventDefault();
    day = Math.max(0, Math.min(last, next));
  }

  /** Braid may have started reading after the range did. */
  const partial = $derived(!!data?.first && !!data.days[0] && data.first > data.days[0].start + 86_400_000);
  const when = (ms: number): string =>
    new Date(ms).toLocaleString('en', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', hour12: false });
</script>

<div id="agents-panel-usage" role="tabpanel" aria-labelledby="agents-tab-usage" class="body">
  <div class="filters">
    <div class="bd-lensbar" role="group" aria-label="Days">
      {#each RANGES as r (r.days)}
        <button class="bd-lens" aria-pressed={days === r.days} onclick={() => (days = r.days)}>{r.label}</button>
      {/each}
    </div>
    {#if total && total.cost !== null}
      <select aria-label="Show" value={measure} onchange={(e) => (want = e.currentTarget.value as Measure)}>
        <option value="cost">Cost</option>
        <option value="output">Tokens</option>
      </select>
    {/if}
  </div>

  {#if error}
    <p class="msg" role="alert">{error}</p>
  {:else if !data || !total}
    <p class="msg" role="status">Adding it up…</p>
  {:else if !total.requests}
    <p class="msg">
      {#if !data.reading}
        Braid isn’t reading usage: <code>~/.braid/settings.toml</code> says <code>usage = false</code>, or has a mistake in it.
      {:else if data.elsewhere}
        No agent worked in this workspace {days === 1 ? 'today' : `in the last ${days} days`}. Elsewhere on this machine: {spent(data.elsewhere)}.
      {:else}
        No usage {days === 1 ? 'today' : `in the last ${days} days`}. Braid reads it from the agents’ own session files as they work.
      {/if}
    </p>
  {:else}
    <div class="all" class:loading aria-busy={loading}>
      <section class="headline" aria-label="In all">
        <p class="big" title={spentInFull(total)}>{total.cost === null ? tokens(total.output) : money(total.cost)}</p>
        <p class="sub">
          {total.cost === null ? 'tokens written' : 'estimate at list price'} · {formatCount(data.session_count, 'session')}
        </p>
        <dl class="facts">
          <div><dt>Tokens written</dt><dd>{tokens(total.output)}</dd></div>
          <div><dt>Read</dt><dd>{tokens(total.input + total.cache_write)}</dd></div>
          <div><dt>From the cache</dt><dd>{tokens(total.cache_read)}</dd></div>
          <div><dt>Lines committed</dt><dd>{formatNumber(written)}</dd></div>
        </dl>
      </section>

      {#if data.days.length > 1}
        <section class="days" aria-label="Per day">
          <!-- One control for both charts: arrows move the day, and it's read out. -->
          <div
            class="charts"
            role="slider"
            tabindex="0"
            aria-label="Day"
            aria-valuemin={1}
            aria-valuemax={data.days.length}
            aria-valuenow={at + 1}
            aria-valuetext={dayWords(at, true)}
            onkeydown={dayKey}
            onpointermove={scrub}
            onpointerdown={scrub}
            onpointerleave={() => (day = null)}
          >
            <DayColumns
              title={chosen ? `${measure === 'cost' ? 'Cost' : 'Tokens written'}, ${chosen.label} highlighted` : measure === 'cost' ? 'Cost' : 'Tokens written'}
              whole={perDay.map((u) => measured(u, measure))}
              part={chosen?.days ?? null}
              {at}
              format={axis}
            />
            {#if written}<DayColumns title="Agents’ lines committed" whole={lines} {at} format={tokens} height={40} />{/if}
            <div class="ends" aria-hidden="true">
              <span>{date(data.days[0]?.start ?? 0)}</span><span>Today</span>
            </div>
          </div>
          <p class="read">{dayWords(at)}</p>
        </section>
      {/if}

      <section class="split" aria-label="Split">
        <div class="split-head">
          <h3>By</h3>
          <div class="bd-lensbar" role="group" aria-label="Split by">
            {#each SPLITS as s (s.id)}
              <button
                class="bd-lens"
                aria-pressed={by === s.id}
                onclick={() => {
                  by = s.id;
                  picked = null;
                }}>{s.label}</button
              >
            {/each}
          </div>
        </div>
        <ul class="series">
          {#each series as s (s.key)}
            <li>
              <button
                class="one"
                aria-pressed={data.days.length > 1 ? picked === s.key : undefined}
                title={spentInFull(s.usage)}
                disabled={data.days.length === 1}
                onclick={() => (picked = picked === s.key ? null : s.key)}
              >
                <span class="name">{s.label}</span>
                <span class="num">
                  {measure === 'cost' && s.usage.cost === null ? `no price · ${tokens(s.usage.output)} tokens` : amount(measured(s.usage, measure))}
                </span>
                <span class="track" aria-hidden="true">
                  <i class:back={picked !== null && picked !== s.key} style:width="{most ? (measured(s.usage, measure) / most) * 100 : 0}%"></i>
                </span>
              </button>
            </li>
          {/each}
        </ul>
      </section>

      {#if data.days.length > 1}
        <section>
          <button class="show-table bd-btn bd-btn--ghost bd-btn--sm" aria-expanded={table} onclick={() => (table = !table)}>
            {table ? 'Hide the table' : 'Show as a table'}
          </button>
          {#if table}
            <div class="table">
              <table>
                <thead><tr><th scope="col">Day</th><th scope="col">Estimate</th><th scope="col">Written</th><th scope="col">Lines committed</th></tr></thead>
                <tbody>
                  {#each data.days as d, i (d.start)}
                    {@const u = perDay[i]}
                    <tr>
                      <th scope="row">{date(d.start)}</th>
                      <td>{!u?.requests ? '–' : u.cost === null ? 'no price' : money(u.cost)}</td>
                      <td>{u?.requests ? tokens(u.output) : '–'}</td>
                      <td>{d.commits ? formatNumber(d.lines + d.mixed) : '–'}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {/if}
        </section>
      {/if}

      <section>
        <h3>Sessions that used most</h3>
        <ol class="sessions">
          {#each data.sessions as s (s.key)}
            <li>
              <button class="ses" disabled={!s.id} title={s.id ? `Open this session${s.started && s.last ? `: ${duration(s.last - s.started)}, from ${when(s.started)}` : ''}` : 'Braid no longer has this session'} onclick={() => s.id && app.openSession(s.id)}>
                <span class="bd-agent bd-agent--done" aria-hidden="true">{s.monogram ?? '?'}</span>
                <span class="name">{title({ name: s.name ?? 'A session Braid no longer has', model: s.model })}</span>
                <span class="num" title={spentInFull(s.usage)}>{s.usage.cost === null ? 'no price' : money(s.usage.cost)}</span>
                <span class="ctx">
                  {[
                    s.repo_name,
                    s.started ? (days === 1 ? when(s.started) : date(s.started)) : null,
                    s.added || s.removed ? plusMinus(s.added ?? 0, s.removed ?? 0) : null,
                  ].filter(Boolean).join(' · ')}
                </span>
              </button>
            </li>
          {/each}
        </ol>
        {#if data.session_count > data.sessions.length}
          <p class="fine">and {formatCount(data.session_count - data.sessions.length, 'more session')}</p>
        {/if}
      </section>

      <p class="fine">
        Tokens as the agents reported them. The estimate uses list prices read on {data.prices_read}; a subscription isn’t billed per
        token.{#if total.unpriced && total.cost !== null}{' '}It leaves out {formatCount(total.unpriced, 'response')} from models with no known price.{/if}{#if !data.reading}{' '}Reading
          is switched off now, so nothing newer is counted.{/if}{#if partial && data.first}{' '}Braid’s oldest usage is from {date(data.first)}.{/if}{#if data.elsewhere}{' '}Outside
          this workspace: {spent(data.elsewhere)}.{/if}
        {#if commits}{' '}Lines committed counts agents’ lines in {formatCount(commits, 'commit')} made on those days.{/if}
      </p>
    </div>
  {/if}
</div>

<style>
  .body {
    overflow-y: auto;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  .filters {
    position: sticky;
    top: 0;
    z-index: 1;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-3) var(--space-2);
    background: var(--surface-raised);
  }
  .filters .bd-lens,
  .split .bd-lens {
    padding: 4px var(--space-2);
  }
  select {
    height: 28px;
    padding: 0 var(--space-1);
    font: var(--label);
    color: var(--ink);
    background: var(--surface-raised);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
  }
  .all {
    display: grid;
    gap: var(--space-4);
    padding: var(--space-1) var(--space-3) var(--space-3);
  }
  /* A reload keeps what's shown, a little quieter. */
  .all.loading {
    opacity: 0.85;
  }
  .headline {
    display: grid;
    gap: 2px;
  }
  .big {
    margin: 0;
    font: var(--display);
  }
  .sub,
  .fine {
    margin: 0;
    color: var(--ink-muted);
  }
  .fine {
    font: 400 var(--label-size) / var(--label-line) var(--font-sans);
  }
  .facts {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 2px var(--space-4);
    margin: var(--space-2) 0 0;
  }
  .facts div {
    display: flex;
    justify-content: space-between;
    gap: var(--space-2);
  }
  dt {
    color: var(--ink-muted);
  }
  dd {
    margin: 0;
    font-variant-numeric: tabular-nums;
  }
  .days {
    display: grid;
    gap: var(--space-2);
  }
  .charts {
    display: grid;
    gap: var(--space-2);
    border-radius: var(--radius-sm);
    touch-action: pan-y;
  }
  .ends {
    display: flex;
    justify-content: space-between;
    font: 400 var(--label-size) / var(--label-line) var(--font-sans);
    color: var(--ink-muted);
  }
  /* Room for two lines, so reading another day never moves the page. */
  .read {
    margin: 0;
    min-height: calc(2 * var(--body-sm-line));
  }
  .split-head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  h3 {
    margin: 0;
    font: var(--label);
    letter-spacing: var(--label-tracking);
    color: var(--ink-muted);
  }
  section {
    display: grid;
    gap: var(--space-2);
    justify-items: stretch;
  }
  section > .bd-btn {
    justify-self: start;
  }
  .series,
  .sessions {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
  }
  .one,
  .ses {
    width: calc(100% + 2 * var(--space-2));
    margin: 0 calc(-1 * var(--space-2));
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: var(--space-1) var(--space-3);
    padding: var(--space-1) var(--space-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--ink);
    font: var(--body-sm);
    text-align: left;
    cursor: pointer;
  }
  .one:disabled,
  .ses:disabled {
    cursor: default;
  }
  .one:not(:disabled):hover,
  .ses:not(:disabled):hover {
    background: var(--surface-sunken);
  }
  .one[aria-pressed='true'] {
    background: var(--accent-soft);
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .num {
    font-variant-numeric: tabular-nums;
  }
  .track {
    grid-column: 1 / -1;
    height: 6px;
  }
  .track i {
    display: block;
    height: 100%;
    min-width: 2px;
    border-radius: 0 3px 3px 0;
    background: var(--lens-4);
  }
  .track i.back {
    background: var(--lens-2);
  }
  .one[aria-pressed='true'] .track i {
    background: var(--lens-5);
  }
  .ses {
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    padding: 6px var(--space-2);
  }
  .ses .bd-agent {
    grid-row: span 2;
  }
  .ctx {
    grid-column: 2 / -1;
    font: var(--code-sm);
    color: var(--ink-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .show-table {
    margin-left: calc(-1 * var(--space-2));
  }
  .table {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-variant-numeric: tabular-nums;
  }
  th,
  td {
    padding: var(--space-1) 0 var(--space-1) var(--space-3);
    border-bottom: 1px solid var(--line);
    text-align: right;
    font-weight: 400;
    white-space: nowrap;
  }
  thead th {
    font: var(--label);
    color: var(--ink-muted);
    white-space: normal;
    vertical-align: bottom;
  }
  th:first-child {
    padding-left: 0;
    text-align: left;
  }
  .msg {
    margin: 0;
    padding: var(--space-3);
    color: var(--ink-muted);
  }
  code {
    font: var(--code-sm);
    color: var(--ink);
  }
  :is(button, select, .charts):focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
</style>
