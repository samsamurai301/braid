<script lang="ts">
  // The agents panel's third tab: a worktree per task. Create one (Braid
  // makes the branch and runs the repo's setup), park it off the map, or
  // remove it with its branch. Removal asks first only when work would be
  // lost, and says exactly what.
  import { onMount, tick } from 'svelte';
  import { markerClass } from '../agents.ts';
  import { ApiError } from '../api.ts';
  import { app } from '../app.svelte.ts';
  import type { Worktree } from '../types.ts';
  import {
    lossFrom,
    sessionsIn,
    setupFailure,
    shortPath,
    slug,
    split,
    summary,
    tags,
    type Loss,
  } from '../worktrees.ts';

  let creating = $state(false);
  let repo = $state('');
  let name = $state('');
  let from = $state('');
  let busy = $state(false);
  let formError = $state<string | null>(null);
  /** Said after an action, for screen readers and sighted people alike. */
  let announce = $state('');
  let showParked = $state(false);
  /** A removal braidd refused because it would lose work, by worktree. */
  let confirming = $state<{ path: string; loss: Loss } | null>(null);
  let notes = $state<Record<string, string>>({});

  let root: HTMLElement;
  let nameInput = $state<HTMLInputElement>();

  const repos = $derived((app.workspace?.repos ?? []).filter((r) => !r.error));
  const groups = $derived(split(app.worktrees));
  const preview = $derived(slug(name));
  const repoName = $derived(repos.find((r) => r.id === repo)?.name ?? '');

  onMount(() => {
    // braidd's last read may be from before a `braid wt` on the command line.
    app.loadWorktrees().catch(() => {});
  });

  // "New worktree" from the palette: show the form, once.
  $effect(() => {
    if (!app.worktreeForm) return;
    app.worktreeForm = false;
    void openForm();
  });

  function failure(e: unknown): string {
    return e instanceof ApiError ? e.message : 'Can’t reach braidd. Is it running?';
  }

  async function openForm(): Promise<void> {
    creating = true;
    formError = null;
    // The repo picked on the map, else the one picked last time, else the first.
    const picked = app.selected ? app.graph.lineage(app.selected).find((n) => n.kind === 'repo')?.id : undefined;
    if (picked && repos.some((r) => r.id === picked)) repo = picked;
    else if (!repos.some((r) => r.id === repo)) repo = repos[0]?.id ?? '';
    await tick();
    nameInput?.focus();
  }

  async function closeForm(): Promise<void> {
    creating = false;
    name = '';
    from = '';
    formError = null;
    await tick();
    root?.querySelector<HTMLElement>('.new')?.focus();
  }

  async function create(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!preview) {
      formError = 'Name the task with letters or digits.';
      return;
    }
    busy = true;
    formError = null;
    try {
      const wt = await app.createWorktree(repo, name, from);
      announce = `Created ${shortPath(wt)} on ${wt.branch ?? 'a new branch'}${wt.setup === 'running' ? '; setting it up' : ''}.`;
      await closeForm();
    } catch (err) {
      formError = failure(err);
    } finally {
      busy = false;
    }
  }

  /** Escape in a field leaves the form (the app's own Escape skips fields). */
  function formKey(e: KeyboardEvent): void {
    if (e.key !== 'Escape') return;
    e.preventDefault();
    e.stopPropagation();
    void closeForm();
  }

  function show(w: Worktree): void {
    const live = sessionsIn(w, app.sessions)[0];
    if (live) app.showSession(live);
    else app.flyTo(w.repo);
  }

  async function park(w: Worktree, parked: boolean): Promise<void> {
    const at = cardIndex(w);
    try {
      await app.parkWorktree(w, parked);
      announce = parked
        ? `Parked ${shortPath(w)}. It stays on disk and leaves the map.`
        : `${shortPath(w)} is back on the map.`;
      // Unparked, it moved lists: keep focus on it. Parked, it may be hidden.
      await focusCard(at, w.path);
    } catch (err) {
      notes[w.path] = failure(err);
    }
  }

  async function setup(w: Worktree): Promise<void> {
    try {
      await app.setupWorktree(w);
      notes[w.path] = 'Running setup again.';
    } catch (err) {
      notes[w.path] = failure(err);
    }
  }

  async function remove(w: Worktree, force: boolean): Promise<void> {
    const at = cardIndex(w);
    try {
      const r = await app.removeWorktree(w, force);
      confirming = null;
      announce = r.deleted_branch
        ? `Removed ${shortPath(w)} and its branch ${r.deleted_branch}.`
        : r.kept_branch
          ? `Removed ${shortPath(w)}. Kept the branch ${r.kept_branch}: Braid didn’t create it.`
          : `Removed ${shortPath(w)}.`;
      await focusCard(at);
    } catch (err) {
      if (err instanceof ApiError && err.status === 409 && !force) {
        confirming = { path: w.path, loss: lossFrom(err.body, err.message) };
        await tick();
        // The safe choice has focus: Enter twice never loses work.
        root?.querySelector<HTMLElement>('.confirm .keep')?.focus();
      } else {
        notes[w.path] = failure(err);
      }
    }
  }

  async function keep(w: Worktree): Promise<void> {
    confirming = null;
    await tick();
    root?.querySelector<HTMLElement>(`[data-path="${CSS.escape(w.path)}"] .remove`)?.focus();
  }

  function cards(): HTMLElement[] {
    return [...(root?.querySelectorAll<HTMLElement>('[data-path]') ?? [])];
  }

  /** Where a card is now, read before an action moves it. */
  function cardIndex(w: Worktree): number {
    return Math.max(
      0,
      cards().findIndex((c) => c.dataset.path === w.path),
    );
  }

  /**
   * After an action moves a card: focus its Park button if it's still shown,
   * else the card now in its place, else "New worktree".
   */
  async function focusCard(at: number, path?: string): Promise<void> {
    await tick();
    const now = cards();
    const same = path ? now.find((c) => c.dataset.path === path)?.querySelector<HTMLElement>('.park') : null;
    const next = now[Math.min(at, now.length - 1)]?.querySelector<HTMLElement>('button');
    (same ?? next ?? root?.querySelector<HTMLElement>('.new'))?.focus();
    if (path) holdFocus = { path, until: Date.now() + HOLD_MS };
  }

  /** How long after an action focus follows its card. */
  const HOLD_MS = 3000;
  /** The card focus should stay on while pushed lists settle. */
  let holdFocus: { path: string; until: number } | null = null;

  // A list pushed just after an action (sometimes from a read that began
  // before it) can rebuild the card and drop focus to the page. Put it back,
  // unless the person has moved it somewhere themselves.
  $effect(() => {
    void app.worktrees;
    const k = holdFocus;
    if (!k || Date.now() > k.until) return;
    void tick().then(() => {
      const a = document.activeElement;
      if (a && a !== document.body) return;
      cards()
        .find((c) => c.dataset.path === k.path)
        ?.querySelector<HTMLElement>('.park')
        ?.focus();
    });
  });

  function badgeClass(tone: string): string {
    return tone ? `bd-badge bd-badge--${tone}` : 'bd-badge';
  }
</script>

{#snippet card(w: Worktree)}
  {@const inside = sessionsIn(w, app.sessions)}
  {@const asking = confirming?.path === w.path ? confirming.loss : null}
  <li data-path={w.path}>
    <article class="bd-session wt" aria-labelledby="wt-{w.id}">
      <header>
        <h4 id="wt-{w.id}" class="bd-mono">{w.name}</h4>
        {#each tags(w) as t (t.label)}
          <span class={badgeClass(t.tone)}>{t.label}</span>
        {/each}
      </header>
      <span class="bd-where">{w.repo_name} · {w.branch ?? 'detached'}</span>
      <span class="summary">{summary(w)}</span>
      {#if inside.length}
        <span class="inside">
          {#each inside.slice(0, 4) as s (s.id)}
            <span class={markerClass(s)} aria-hidden="true">{s.monogram}</span>
          {/each}
          {inside.length === 1 ? `${inside[0]?.name} works here` : `${inside.length} agents work here`}
        </span>
      {/if}
      {#if w.setup === 'failed'}
        <p class="note">
          {setupFailure(w)}
          {#if w.setup_log}Its output is in <code>{w.setup_log}</code>.{/if}
        </p>
      {/if}
      <div class="bd-actions">
        {#if !w.missing}
          <button class="bd-btn bd-btn--sm" onclick={() => show(w)}>Show on map</button>
          <button class="bd-btn bd-btn--ghost bd-btn--sm park" onclick={() => park(w, !w.parked)}>
            {w.parked ? 'Unpark' : 'Park'}
          </button>
        {/if}
        {#if w.setup === 'failed'}
          <button class="bd-btn bd-btn--ghost bd-btn--sm" onclick={() => setup(w)}>Run setup again</button>
        {/if}
        <button
          class="bd-btn bd-btn--ghost bd-btn--sm remove"
          disabled={w.setup === 'running'}
          title={w.setup === 'running' ? 'Setup is still running' : undefined}
          onclick={() => remove(w, false)}>Remove worktree</button
        >
      </div>
      {#if asking}
        <div class="confirm" role="group" aria-label="Confirm removing {w.name}">
          <p><strong>{asking.message}</strong> Removing it loses them.</p>
          {#if asking.uncommitted.length}
            <ul class="paths">
              {#each asking.uncommitted.slice(0, 5) as p (p)}
                <li>{p}</li>
              {/each}
              {#if asking.uncommitted.length > 5}<li>+{asking.uncommitted.length - 5} more</li>{/if}
            </ul>
          {/if}
          <div class="bd-actions">
            <button class="bd-btn bd-btn--sm bd-btn--danger" onclick={() => remove(w, true)}>Remove anyway</button>
            <button class="bd-btn bd-btn--ghost bd-btn--sm keep" onclick={() => keep(w)}>Keep it</button>
          </div>
        </div>
      {/if}
      {#if notes[w.path]}
        <p class="note" role="status">{notes[w.path]}</p>
      {/if}
    </article>
  </li>
{/snippet}

<div id="agents-panel-worktrees" role="tabpanel" aria-labelledby="agents-tab-worktrees" class="body" bind:this={root}>
  <div class="top">
    {#if !creating}
      <button class="bd-btn bd-btn--primary bd-btn--sm new" onclick={openForm} disabled={!repos.length}
        >New worktree</button
      >
    {/if}
    <p class="announce" role="status">{announce}</p>
  </div>

  {#if creating}
    <form class="create" aria-label="New worktree" onsubmit={create}>
      <label>
        <span>Task</span>
        <input
          bind:this={nameInput}
          bind:value={name}
          onkeydown={formKey}
          placeholder="fix cart totals"
          autocomplete="off"
          required
        />
      </label>
      <label>
        <span>Repo</span>
        <select bind:value={repo} onkeydown={formKey}>
          {#each repos as r (r.id)}
            <option value={r.id}>{r.name}</option>
          {/each}
        </select>
      </label>
      <label>
        <span>From</span>
        <input
          bind:value={from}
          onkeydown={formKey}
          placeholder="the default branch"
          autocomplete="off"
          spellcheck="false"
        />
      </label>
      <p class="hint">
        {#if preview}
          Braid makes <code>{repoName}.worktrees/{preview}</code> on the branch <code>braid/{preview}</code>, then runs the
          repo’s setup if it has one.
        {:else}
          Braid makes a worktree and a branch named after the task.
        {/if}
      </p>
      {#if formError}
        <p class="error" role="alert">{formError}</p>
      {/if}
      <div class="bd-actions">
        <button type="submit" class="bd-btn bd-btn--primary bd-btn--sm" disabled={busy}>Create worktree</button>
        <button type="button" class="bd-btn bd-btn--ghost bd-btn--sm" onclick={closeForm}>Cancel</button>
      </div>
    </form>
  {/if}

  {#if groups.live.length === 0 && groups.parked.length === 0}
    <p class="empty">
      No worktrees yet. Give each task its own worktree and branch, so agents never edit the same checkout. From a
      terminal: <code>braid wt new &lt;task&gt;</code>.
    </p>
  {:else}
    {#if groups.live.length}
      <ul class="list cards" aria-label="Worktrees">
        {#each groups.live as w (w.path)}
          {@render card(w)}
        {/each}
      </ul>
    {/if}
    {#if groups.parked.length}
      <button
        class="disclosure"
        aria-expanded={showParked}
        aria-controls="worktrees-parked"
        onclick={() => (showParked = !showParked)}
      >
        <span aria-hidden="true">{showParked ? '▾' : '▸'}</span> Parked <span class="count">{groups.parked.length}</span>
      </button>
      {#if showParked}
        <ul id="worktrees-parked" class="list cards" aria-label="Parked worktrees">
          {#each groups.parked as w (w.path)}
            {@render card(w)}
          {/each}
        </ul>
      {/if}
    {/if}
  {/if}
  <p class="rule">
    Parked worktrees stay on disk and leave the map. Removing one deletes the branch Braid made for it, never a branch it
    didn’t make.
  </p>
</div>

<style>
  .body {
    overflow-y: auto;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  .top {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-3) 0;
  }
  .new {
    flex: none;
    white-space: nowrap;
  }
  .announce {
    flex: 1;
    min-width: 0;
    margin: 0;
    color: var(--ink-muted);
    overflow-wrap: anywhere;
  }
  .announce:empty {
    display: none;
  }
  .create {
    display: grid;
    gap: var(--space-2);
    margin: var(--space-3) var(--space-3) 0;
    padding: var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface);
  }
  label {
    display: grid;
    grid-template-columns: 48px minmax(0, 1fr);
    align-items: center;
    gap: var(--space-2);
    font: var(--label);
    letter-spacing: var(--label-tracking);
    color: var(--ink-muted);
  }
  input,
  select {
    height: 30px;
    min-width: 0;
    padding: 0 var(--space-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    background: var(--surface-sunken);
    color: var(--ink);
    font: var(--body-sm);
  }
  input::placeholder {
    color: var(--ink-muted);
  }
  .hint,
  .error {
    margin: 0;
    color: var(--ink-muted);
    overflow-wrap: anywhere;
  }
  .error {
    color: var(--crit);
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .cards {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3);
  }
  .wt {
    width: auto;
  }
  .wt header {
    flex-wrap: wrap;
  }
  .wt h4 {
    font: var(--code-sm);
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .summary {
    color: var(--ink);
  }
  .bd-where,
  .note {
    overflow-wrap: anywhere;
  }
  .inside {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--ink-muted);
  }
  .bd-actions {
    flex-wrap: wrap;
  }
  .note {
    margin: 0;
    color: var(--ink-muted);
  }
  .confirm {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--crit);
    border-radius: var(--radius-md);
  }
  .confirm p {
    margin: 0;
  }
  .paths {
    margin: 0;
    padding-left: var(--space-4);
    font: var(--code-sm);
    overflow-wrap: anywhere;
  }
  .disclosure {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    width: 100%;
    padding: var(--space-2) var(--space-3);
    border: 0;
    border-top: 1px solid var(--line);
    background: transparent;
    color: var(--ink-muted);
    font: var(--label);
    letter-spacing: var(--label-tracking);
    text-align: left;
    cursor: pointer;
  }
  .count {
    font: var(--code-sm);
    font-variant-numeric: tabular-nums;
  }
  .empty,
  .rule {
    margin: 0;
    padding: var(--space-3);
    color: var(--ink-muted);
  }
  .rule {
    border-top: 1px solid var(--line);
  }
  code {
    font: var(--code-sm);
    color: var(--ink);
  }
  .bd-btn:focus-visible,
  .disclosure:focus-visible,
  input:focus-visible,
  select:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
  .bd-btn:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }
</style>
