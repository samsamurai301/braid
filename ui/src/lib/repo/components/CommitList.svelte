<script lang="ts">
  // The commit list: search and filters on top, then virtual rows with the
  // graph lanes braidd laid out, ref labels, the AI mark, author, date and
  // SHA. Click picks, ⌘ or Ctrl click adds, Shift click picks a range; two
  // picked commits compare, more cherry-pick or revert together. A merge's
  // chevron (or z) collapses the commits its side brought in.
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import GitBranch from '@lucide/svelte/icons/git-branch';
  import Filter from '@lucide/svelte/icons/list-checks';
  import Search from '@lucide/svelte/icons/search';
  import X from '@lucide/svelte/icons/x';
  import { tick } from 'svelte';
  import { ago } from '../../format.ts';
  import { graphLabel, graphWidth, laneColour, laneX, nodeShape, NODE_R, rowPaths } from '../graph.ts';
  import { sideCount } from '../collapse.ts';
  import { COLUMNS, fit, resetWidth, resize, widthKey, widthOf, type ColumnId } from '../columns.ts';
  import { listMove } from '../keys.ts';
  import { columnItems, commitMenu } from '../menus.ts';
  import { refName, shownLabel } from '../shown.ts';
  import { repo } from '../store.svelte.ts';
  import { dateTime, monogram, plural, refWords, short } from '../text.ts';
  import type { LogCommit } from '../types.ts';
  import RefPicker from './RefPicker.svelte';

  /** Row height: --space-6. */
  const ROW = 32;
  const OVERSCAN = 8;
  /** Hidden or picked branches named under the search. */
  const CHIPS = 8;

  let scroller = $state<HTMLElement>();
  let list = $state<HTMLElement>();
  let top = $state(0);
  let height = $state(600);
  let width = $state(1000);
  let anchor = $state<string | null>(null);
  let filters = $state(false);
  let q = $state(repo.query.q);
  let author = $state(repo.query.author);
  let path = $state(repo.query.path);
  let content = $state(repo.query.content);
  let timer: ReturnType<typeof setTimeout> | null = null;

  // A search ended from elsewhere (a parent link) empties its field.
  const asked = $derived(repo.searching);
  $effect(() => {
    if (!asked) q = author = path = content = '';
  });

  const commits = $derived(repo.log?.commits ?? []);
  const graph = $derived(repo.log?.graph ?? null);
  const lanes = $derived(graph ? Math.min(graphWidth(repo.log?.width ?? 1), 220) : 16);
  const head = $derived(repo.state?.head.sha ?? null);
  const index = $derived(new Map(commits.map((c, i) => [c.sha, i])));
  const cursor = $derived(repo.selected ? (index.get(repo.selected) ?? -1) : -1);
  const picked = $derived(new Set(repo.picked));
  const byId = $derived(new Map(commits.map((c) => [c.sha, c])));
  /** Commits a merge's side brought in, worked out once per log. */
  const sides = $derived.by(() => {
    void commits;
    return new Map<string, number>();
  });

  /** What a merge's chevron hides or shows: braidd's count while it's
   * collapsed, else what collapsing it would hide in this list. */
  function merged(c: LogCommit): number {
    if (c.parents.length < 2) return 0;
    if ((c.collapsed ?? 0) > 0) return c.collapsed ?? 0;
    let n = sides.get(c.sha);
    if (n === undefined) {
      n = sideCount(commits, c.sha, byId);
      sides.set(c.sha, n);
    }
    return n;
  }

  function foldLabel(c: LogCommit): string {
    const n = merged(c);
    return (c.collapsed ?? 0) > 0 ? `Show the ${plural(n, 'commit')} merged here` : `Collapse the ${plural(n, 'commit')} merged here`;
  }

  /** Commits to push and to pull, as braidd worked them out. */
  const marks = $derived({ push: new Set(repo.log?.push ?? []), pull: new Set(repo.log?.pull ?? []) });

  const first = $derived(Math.max(0, Math.floor(top / ROW) - OVERSCAN));
  const last = $derived(Math.min(commits.length, Math.ceil((top + height) / ROW) + OVERSCAN));
  const rows = $derived(commits.slice(first, last).map((c, k) => ({ c, i: first + k })));

  /** Too narrow for them all: the SHA, author and date give way. */
  const laid = $derived(fit(repo.columns, lanes + 8, width));
  const cols = $derived(laid.template);
  const shows = $derived(new Set(laid.shown));
  /** How wide the graph is drawn: its lanes, or what the person set. */
  const gw = $derived(widthOf(repo.columns, 'graph', lanes + 8) - 8);
  /** Widened, the SHA column shows more of it. */
  const shaWidth = $derived(widthOf(repo.columns, 'sha', 0));
  /** The scrollbar's room, so the header lines up with the rows. */
  let gutter = $state(0);

  function startColumn(id: ColumnId, e: PointerEvent): void {
    if (e.button !== 0) return;
    e.preventDefault();
    const target = e.currentTarget as HTMLElement;
    const from = widthOf(repo.columns, id, lanes + 8);
    const way = id === 'graph' ? 1 : -1;
    target.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent): void => repo.setColumns(resize(repo.columns, id, from + way * (ev.clientX - e.clientX)));
    const stop = (): void => {
      target.removeEventListener('pointermove', move);
      target.removeEventListener('pointerup', stop);
      target.removeEventListener('pointercancel', stop);
    };
    target.addEventListener('pointermove', move);
    target.addEventListener('pointerup', stop);
    target.addEventListener('pointercancel', stop);
  }

  function columnKey(id: ColumnId, e: KeyboardEvent): void {
    const w = widthKey(id, widthOf(repo.columns, id, lanes + 8), e.key, e.shiftKey);
    if (w === null) return;
    e.preventDefault();
    repo.setColumns(resize(repo.columns, id, w));
  }

  function columnsMenu(at: { x: number; y: number } | HTMLElement): void {
    repo.openMenu('Columns', columnItems(), at);
  }

  /** Refs the graph leaves out, or the only ones it shows. */
  const left = $derived(repo.query.scope === 'refs' ? repo.query.refs : repo.query.scope === 'all' ? repo.query.hide : []);

  const searching = $derived(repo.searching);

  $effect(() => {
    if (!scroller) return;
    const ro = new ResizeObserver(() => {
      height = scroller?.clientHeight ?? 600;
      width = scroller?.clientWidth ?? 1000;
      gutter = scroller ? scroller.offsetWidth - scroller.clientWidth : 0;
    });
    ro.observe(scroller);
    return () => ro.disconnect();
  });

  // Near the end: load the next page.
  $effect(() => {
    if (repo.log?.more && !repo.logLoading && last >= commits.length - 40) void repo.loadLog(true);
  });

  function onScroll(): void {
    top = scroller?.scrollTop ?? 0;
  }

  function reveal(i: number): void {
    if (!scroller) return;
    const y = i * ROW;
    // Far away: put it in the middle, with what surrounds it.
    const away = y < scroller.scrollTop - scroller.clientHeight || y > scroller.scrollTop + 2 * scroller.clientHeight;
    if (away) scroller.scrollTop = y - (scroller.clientHeight - ROW) / 2;
    else if (y < scroller.scrollTop) scroller.scrollTop = y;
    else if (y + ROW > scroller.scrollTop + scroller.clientHeight) scroller.scrollTop = y + ROW - scroller.clientHeight;
    top = scroller.scrollTop;
  }

  // Selected from elsewhere (a ref in the sidebar, a parent link): scroll to it.
  $effect(() => {
    const i = cursor;
    if (i >= 0) void tick().then(() => reveal(i));
  });

  function pick(c: LogCommit, e: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean }): void {
    const i = index.get(c.sha) ?? 0;
    if (e.shiftKey && anchor && index.has(anchor)) {
      const a = index.get(anchor) ?? i;
      const [lo, hi] = a < i ? [a, i] : [i, a];
      repo.picked = commits.slice(lo, hi + 1).map((x) => x.sha);
    } else if (e.metaKey || e.ctrlKey) {
      repo.picked = picked.has(c.sha) ? repo.picked.filter((s) => s !== c.sha) : [...repo.picked, c.sha];
      anchor = c.sha;
      if (!repo.picked.length) repo.picked = [c.sha];
    } else {
      repo.picked = [c.sha];
      anchor = c.sha;
    }
    repo.selected = c.sha;
    repo.compare = null;
    repo.mode = 'history';
  }

  function onKey(e: KeyboardEvent): void {
    if (!commits.length) return;
    const page = Math.max(1, Math.floor(height / ROW) - 1);
    const next = listMove(e.key, cursor < 0 ? -1 : cursor, commits.length, page);
    if (next !== null && !e.metaKey && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      const c = commits[cursor < 0 ? 0 : next];
      if (c) pick(c, { shiftKey: e.shiftKey, metaKey: false, ctrlKey: false });
      return;
    }
    const c = commits[cursor];
    if (!c) return;
    if (e.key === 'z' && !e.metaKey && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      if (merged(c) > 0) repo.toggleMerge(c.sha);
      else repo.say(c.parents.length > 1 ? 'This merge brings in no commits of its own here.' : 'Only merges collapse.');
      return;
    }
    if (e.key === ' ') {
      e.preventDefault();
      repo.quickLook = repo.quickLook === c.sha ? null : c.sha;
    } else if (e.key === 'Enter') {
      e.preventDefault();
      document.getElementById('commit-details')?.focus();
    } else if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
      e.preventDefault();
      const row = document.getElementById(`c-${c.sha}`);
      repo.openMenu(`Commit ${short(c.sha)}`, commitMenu(c), row ?? { x: 200, y: 200 });
    } else if (e.key === 'Escape' && repo.quickLook) {
      e.preventDefault();
      e.stopPropagation();
      repo.quickLook = null;
    }
  }

  function search(): void {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => repo.setQuery({ q, author, path, content }), 250);
  }

  function clear(): void {
    q = author = path = content = '';
    repo.setQuery({ q: '', author: '', path: '', content: '' });
  }

  function newest(): void {
    q = author = path = content = '';
    repo.setQuery({ q: '', author: '', path: '', content: '', at: '' });
    if (scroller) scroller.scrollTop = 0;
    top = 0;
    list?.focus();
  }

  function rowLabel(c: LogCommit): string {
    const parts = [c.subject, `${c.author}, ${ago(c.time)}`, short(c.sha)];
    if (c.refs.length) parts.push(c.refs.map(refWords).join(', '));
    if (c.ai) parts.push('has lines an agent wrote');
    if ((c.collapsed ?? 0) > 0) parts.push(`${plural(c.collapsed ?? 0, 'commit')} merged here collapsed`);
    if (marks.push.has(c.sha)) parts.push('not pushed yet');
    if (marks.pull.has(c.sha)) parts.push('to pull');
    const g = graphLabel(c);
    if (g) parts.push(g);
    return parts.join(', ');
  }
</script>

{#snippet divider(id: ColumnId)}
  {@const c = COLUMNS.find((x) => x.id === id)}
  <!-- A focusable separator is a widget (WAI-ARIA window splitter). -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <span
    class="divider"
    class:after={id === 'graph'}
    role="separator"
    aria-orientation="vertical"
    aria-label="Width of the {c?.label} column"
    aria-valuemin={c?.min}
    aria-valuemax={c?.max}
    aria-valuenow={widthOf(repo.columns, id, lanes + 8)}
    tabindex="0"
    title="Drag to resize, double-click to reset"
    onpointerdown={(e) => startColumn(id, e)}
    onkeydown={(e) => columnKey(id, e)}
    ondblclick={() => repo.setColumns(resetWidth(repo.columns, id))}
  ></span>
{/snippet}

<section class="commits" aria-label="Commit history">
  <div class="search">
    <label class="q">
      <Search size={16} strokeWidth={1.5} aria-hidden="true" />
      <span class="sr-only">Search commits</span>
      <input
        id="commit-search"
        type="search"
        bind:value={q}
        oninput={search}
        onkeydown={(e) => {
          if (e.key !== 'Enter' && e.key !== 'ArrowDown') return;
          e.preventDefault();
          list?.focus();
        }}
        placeholder="Search messages or SHAs"
        autocomplete="off"
        spellcheck="false"
        aria-keyshortcuts="/"
      />
    </label>
    <button
      class="bd-btn bd-btn--ghost bd-btn--sm"
      aria-pressed={filters}
      aria-controls="commit-filters"
      onclick={() => (filters = !filters)}
    >
      <Filter size={16} strokeWidth={1.5} aria-hidden="true" />
      Filters
    </button>
    <button
      id="ref-picker-button"
      class="bd-btn bd-btn--ghost bd-btn--sm shown"
      aria-expanded={repo.choosing}
      aria-controls="ref-picker"
      title="Choose the branches in the graph"
      onclick={() => (repo.choosing = !repo.choosing)}
    >
      <GitBranch size={16} strokeWidth={1.5} aria-hidden="true" />
      <span class="sr-only">Branches in the graph: </span><span class="shownname">{shownLabel(repo.shown)}</span>
    </button>
    {#if searching}
      <button class="bd-btn bd-btn--ghost bd-btn--sm" onclick={clear}>
        <X size={16} strokeWidth={1.5} aria-hidden="true" />
        Clear search
      </button>
    {/if}
  </div>
  {#if filters}
    <div class="filters" id="commit-filters">
      <label>
        <span>Author</span>
        <input type="text" bind:value={author} oninput={search} autocomplete="off" spellcheck="false" />
      </label>
      <label>
        <span>Path</span>
        <input type="text" class="mono" bind:value={path} oninput={search} autocomplete="off" spellcheck="false" />
      </label>
      <label>
        <span>Changed text</span>
        <input type="text" class="mono" bind:value={content} oninput={search} autocomplete="off" spellcheck="false" />
      </label>
      <label>
        <span>Order</span>
        <select value={repo.query.order} onchange={(e) => repo.setQuery({ order: e.currentTarget.value as 'topo' | 'date' })}>
          <option value="topo">Topological</option>
          <option value="date">By date</option>
        </select>
      </label>
      <label class="check">
        <input
          type="checkbox"
          checked={repo.query.first_parent}
          onchange={(e) => repo.setQuery({ first_parent: e.currentTarget.checked })}
        />
        <span>First parents only</span>
      </label>
      <label class="check">
        <input type="checkbox" checked={repo.query.reflog} onchange={(e) => repo.setQuery({ reflog: e.currentTarget.checked })} />
        <span>Lost commits</span>
      </label>
    </div>
  {/if}

  {#if repo.choosing}<RefPicker />{/if}
  {#if left.length}
    <div class="chips" role="group" aria-label={repo.query.scope === 'refs' ? 'Branches picked' : 'Branches hidden'}>
      <span>{repo.query.scope === 'refs' ? 'Showing only' : 'Hidden'}</span>
      {#each left.slice(0, CHIPS) as ref (ref)}
        {@const picked = repo.query.scope === 'refs'}
        <button
          class="chip"
          aria-label={picked ? `Stop showing ${refName(ref)}` : `Show ${refName(ref)}`}
          title={picked ? `Stop showing ${refName(ref)}` : `Show ${refName(ref)}`}
          onclick={() => repo.showRef(ref, !picked)}
        >
          <span>{refName(ref)}</span>
          <X size={12} strokeWidth={1.5} aria-hidden="true" />
        </button>
      {/each}
      {#if left.length > CHIPS}
        <button class="bd-btn bd-btn--ghost bd-btn--sm" onclick={() => (repo.choosing = true)}>{left.length - CHIPS} more</button>
      {/if}
      <button class="bd-btn bd-btn--ghost bd-btn--sm" onclick={() => repo.setQuery({ scope: 'all', refs: [], hide: [] })}>Show all</button>
    </div>
  {/if}

  {#if repo.log?.skip}
    <div class="chips" role="status">
      <span>{repo.log.skip.toLocaleString('en')} newer commits are above these.</span>
      <button class="bd-btn bd-btn--ghost bd-btn--sm" onclick={newest}>Back to the newest</button>
    </div>
  {/if}

  <!-- The rows name their own parts for screen readers: here only the
       dividers and the columns button are for them. -->
  <div
    class="columns"
    role="group"
    aria-label="Columns"
    style:grid-template-columns={cols}
    style:margin-right="{gutter}px"
    oncontextmenu={(e) => {
      e.preventDefault();
      columnsMenu({ x: e.clientX, y: e.clientY });
    }}
  >
    {#if shows.has('graph')}
      <span class="col"><span aria-hidden="true">{gw >= 48 ? 'Graph' : ''}</span>{@render divider('graph')}</span>
    {/if}
    <span class="col" aria-hidden="true">Subject</span>
    {#each COLUMNS as c (c.id)}
      {#if c.id !== 'graph' && shows.has(c.id)}
        <span class="col">{@render divider(c.id)}<span aria-hidden="true">{c.label}</span></span>
      {/if}
    {/each}
    <button class="pickcols" aria-label="Choose columns" title="Choose columns" onclick={(e) => columnsMenu(e.currentTarget)}>
      <Ellipsis size={14} strokeWidth={1.5} aria-hidden="true" />
    </button>
  </div>

  <div class="scroller" bind:this={scroller} onscroll={onScroll}>
    <div
      class="rows"
      role="listbox"
      aria-label="Commits"
      aria-multiselectable="true"
      aria-busy={repo.logLoading ? 'true' : undefined}
      tabindex="0"
      bind:this={list}
      aria-activedescendant={repo.selected && cursor >= first && cursor < last ? `c-${repo.selected}` : undefined}
      onkeydown={onKey}
      style:height="{commits.length * ROW}px"
    >
      {#each rows as { c, i } (c.sha)}
        {@const g = graph?.[i]}
        {@const shape = nodeShape(c, head)}
        {@const colour = laneColour(g?.color ?? 0)}
        <div
          id="c-{c.sha}"
          role="option"
          tabindex="-1"
          aria-selected={picked.has(c.sha)}
          aria-label={rowLabel(c)}
          class="row"
          class:cursor={c.sha === repo.selected}
          class:picked={picked.has(c.sha)}
          class:head={c.sha === head}
          style:transform="translateY({i * ROW}px)"
          style:grid-template-columns={cols}
          onclick={(e) => {
            pick(c, e);
            list?.focus();
          }}
          ondblclick={() => document.getElementById('commit-details')?.focus()}
          oncontextmenu={(e) => {
            e.preventDefault();
            if (!picked.has(c.sha)) pick(c, { shiftKey: false, metaKey: false, ctrlKey: false });
            repo.openMenu(`Commit ${short(c.sha)}`, commitMenu(c), { x: e.clientX, y: e.clientY });
          }}
          onkeydown={() => {}}
        >
          {#if shows.has('graph')}
            <svg class="graph" width={gw} height={ROW} aria-hidden="true">
              {#if g}
                {#each rowPaths(g, ROW) as p, k (k)}
                  <path d={p.d} stroke={p.colour} />
                {/each}
                {#if shape === 'stash'}
                  <rect
                    x={laneX(g.lane) - NODE_R}
                    y={ROW / 2 - NODE_R}
                    width={NODE_R * 2}
                    height={NODE_R * 2}
                    fill="var(--surface-raised)"
                    stroke={colour}
                  />
                {:else}
                  <circle
                    cx={laneX(g.lane)}
                    cy={ROW / 2}
                    r={shape === 'head' ? NODE_R + 1.5 : NODE_R}
                    fill={shape === 'merge' ? 'var(--surface-raised)' : colour}
                    stroke={shape === 'head' ? 'var(--ink)' : colour}
                    stroke-width={shape === 'head' ? 2 : 1.5}
                  />
                {/if}
              {:else}
                <circle cx={8} cy={ROW / 2} r={3} fill="var(--ink-muted)" />
              {/if}
            </svg>
          {/if}
          <span class="subject">
            {#if merged(c) > 0}
              {@const folded = (c.collapsed ?? 0) > 0}
              <button
                class="fold"
                tabindex="-1"
                aria-label={foldLabel(c)}
                aria-expanded={!folded}
                aria-keyshortcuts="z"
                title="{foldLabel(c)} (z)"
                onclick={(e) => {
                  e.stopPropagation();
                  repo.toggleMerge(c.sha);
                }}
              >
                {#if folded}<ChevronRight size={14} strokeWidth={1.5} aria-hidden="true" />{:else}<ChevronDown
                    size={14}
                    strokeWidth={1.5}
                    aria-hidden="true"
                  />{/if}
              </button>
            {/if}
            {#each c.refs as l (l.kind + l.name)}
              <span
                class="ref {l.kind}"
                class:current={l.current}
                style:--lane={colour}
                title={refWords(l)}>{l.kind === 'head' ? 'HEAD' : l.name}</span
              >
            {/each}
            {#if marks.push.has(c.sha)}<span class="flow" title="Not pushed yet">↑</span>{/if}
            {#if marks.pull.has(c.sha)}<span class="flow" title="To pull">↓</span>{/if}
            {#if c.ai}<span class="bd-auth bd-auth--ai ai" title="Has lines an agent wrote"></span>{/if}
            <span class="text">{c.subject}</span>
            {#if (c.collapsed ?? 0) > 0}
              <span class="folded" title="{plural(c.collapsed ?? 0, 'commit')} merged here, collapsed">+{c.collapsed}</span>
            {/if}
          </span>
          {#if shows.has('author')}
            <span class="author" title={c.email}>
              <span class="avatar" aria-hidden="true">{monogram(c.author)}</span>
              <span class="name">{c.author}</span>
            </span>
          {/if}
          {#if shows.has('date')}<span class="date" title={dateTime(c.time)}>{ago(c.time)}</span>{/if}
          {#if shows.has('sha')}<span class="sha">{shaWidth > 90 ? c.sha : short(c.sha)}</span>{/if}
        </div>
      {/each}
    </div>
    {#if !commits.length && !repo.logLoading}
      <p class="empty">
        {#if searching}No commits match this search.{:else if repo.state?.head.unborn}No commits yet. Make the first one in Local
          changes.{:else}No commits to show.{/if}
      </p>
    {/if}
    {#if repo.log?.more && repo.query.limit >= 5000}
      <p class="end">
        {repo.log.skip ? 'Older commits are below these.' : 'Showing the newest 5,000 commits.'} Search a message, or paste a SHA, to find older ones.
      </p>
    {/if}
  </div>
</section>

<style>
  /* A column, not fixed grid rows: the optional parts above come and go,
     and the main area must take the free space either way. */
  .commits {
    display: flex;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
    background: var(--surface-raised);
  }
  .search {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--line);
  }
  .q {
    flex: 1;
    min-width: 120px;
    display: flex;
    align-items: center;
    gap: var(--space-2);
    height: 30px;
    padding: 0 var(--space-2);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    color: var(--ink-muted);
  }
  .q:focus-within {
    border-color: var(--line-strong);
  }
  .q input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: none;
    background: transparent;
    font: var(--body-sm);
    color: var(--ink);
  }
  select,
  .filters input[type='text'] {
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    height: 30px;
    padding: 0 var(--space-2);
  }
  .bd-btn[aria-pressed='true'] {
    background: var(--accent-soft);
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
    padding: var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--line);
    background: var(--surface);
  }
  .filters label {
    display: grid;
    gap: 2px;
    font: var(--label);
    color: var(--ink-muted);
  }
  .filters label.check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    align-self: end;
    height: 30px;
    font: var(--body-sm);
    color: var(--ink);
  }
  .check input {
    accent-color: var(--accent);
  }
  .mono {
    font: var(--code-sm) !important;
  }
  .shownname {
    max-width: 160px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .shown[aria-expanded='true'] {
    background: var(--accent-soft);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-2);
    padding: var(--space-1) var(--space-3);
    border-bottom: 1px solid var(--line);
    background: var(--surface);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    max-width: 220px;
    height: 22px;
    padding: 0 var(--space-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-pill);
    background: var(--surface-raised);
    color: var(--ink);
    font: var(--code-sm);
    cursor: pointer;
  }
  .chip:hover {
    background: var(--surface-sunken);
  }
  .chip span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .columns {
    display: grid;
    gap: var(--space-2);
    padding: 0 var(--space-3) 0 var(--space-2);
    height: 26px;
    align-items: center;
    font: var(--eyebrow);
    letter-spacing: var(--eyebrow-tracking);
    text-transform: uppercase;
    color: var(--ink-muted);
    border-bottom: 1px solid var(--line);
    position: relative;
    flex: none;
  }
  .col {
    position: relative;
    display: flex;
    align-items: center;
    height: 100%;
    min-width: 0;
    white-space: nowrap;
  }
  .col > span:not(.divider) {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* Wider than it looks, so it is easy to grab. */
  .divider {
    position: absolute;
    top: 0;
    bottom: 0;
    left: calc(-1 * var(--space-2) - 1px);
    width: 11px;
    cursor: col-resize;
    touch-action: none;
  }
  .divider.after {
    left: auto;
    right: calc(-1 * var(--space-2) - 1px);
  }
  .divider::after {
    content: '';
    position: absolute;
    top: 6px;
    bottom: 6px;
    left: 5px;
    width: 1px;
    background: var(--line-strong);
  }
  .divider:hover::after,
  .divider:focus-visible::after {
    top: 0;
    bottom: 0;
    left: 4px;
    width: 3px;
    background: var(--accent);
  }
  .divider:focus-visible {
    outline: none;
  }
  .pickcols {
    position: absolute;
    right: 2px;
    top: 3px;
    width: 20px;
    height: 20px;
    display: grid;
    place-items: center;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: var(--surface-raised);
    color: var(--ink-muted);
    cursor: pointer;
  }
  .pickcols:hover {
    background: var(--surface-sunken);
    color: var(--ink);
  }
  .scroller {
    flex: 1;
    overflow: auto;
    min-height: 0;
    position: relative;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  .rows {
    position: relative;
    outline: none;
  }
  .rows:focus-visible .cursor {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  .row {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    height: 32px;
    display: grid;
    gap: var(--space-2);
    align-items: center;
    padding: 0 var(--space-3) 0 var(--space-2);
    font: var(--body-sm);
    cursor: default;
    border-bottom: 1px solid color-mix(in srgb, var(--line) 50%, transparent);
  }
  .row:hover {
    background: var(--surface-sunken);
  }
  .row.picked {
    background: var(--accent-soft);
  }
  .graph {
    overflow: hidden;
    fill: none;
  }
  .graph path {
    fill: none;
    stroke-width: var(--stroke-mark);
  }
  .subject {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
  }
  .text {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .row.head .text {
    font-weight: 600;
  }
  .ref {
    flex: none;
    max-width: 180px;
    overflow: hidden;
    text-overflow: ellipsis;
    font: var(--code-sm);
    padding: 0 var(--space-1);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--surface-raised);
    color: var(--ink);
  }
  /* The lane's colour, so a label reads as part of its line in the graph. */
  .ref::before {
    content: '';
    display: inline-block;
    width: 6px;
    height: 6px;
    margin-right: var(--space-1);
    border-radius: var(--radius-pill);
    background: var(--lane, var(--ink-muted));
    vertical-align: middle;
  }
  .ref.current {
    font-weight: 600;
    border-color: var(--ink);
  }
  .ref.remote {
    border-style: dashed;
    color: var(--ink-muted);
  }
  .ref.tag::before {
    content: '#';
    color: var(--ink-muted);
    margin-right: 1px;
  }
  .ref.head {
    background: var(--ink);
    color: var(--surface-raised);
    border-color: var(--ink);
  }
  .ref.stash {
    border-style: dotted;
    color: var(--ink-muted);
  }
  /* A bisect's marks: a sign of their own, not the lane's colour. */
  .ref:is(.bisect-good, .bisect-bad, .bisect-skip)::before {
    content: '–';
    width: auto;
    height: auto;
    background: none;
  }
  .ref.bisect-good {
    color: var(--ok);
    border-color: var(--ok);
  }
  .ref.bisect-good::before {
    content: '✓';
  }
  .ref.bisect-bad {
    color: var(--crit);
    border-color: var(--crit);
  }
  .ref.bisect-bad::before {
    content: '✕';
  }
  .ref.bisect-skip {
    color: var(--ink-muted);
  }
  .fold {
    flex: none;
    width: 18px;
    height: 18px;
    display: grid;
    place-items: center;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--ink-muted);
    cursor: pointer;
  }
  .fold:hover {
    background: var(--surface-raised);
    color: var(--ink);
  }
  .folded {
    flex: none;
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .flow {
    flex: none;
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .ai {
    flex: none;
  }
  .author {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
    color: var(--ink-muted);
  }
  .avatar {
    flex: none;
    display: grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: var(--radius-pill);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    font: 600 9px/1 var(--font-mono);
    color: var(--ink-muted);
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .date {
    color: var(--ink-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sha {
    font: var(--code-sm);
    color: var(--ink-muted);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .empty,
  .end {
    margin: var(--space-5);
    font: var(--body-sm);
    color: var(--ink-muted);
    text-align: center;
  }
</style>
