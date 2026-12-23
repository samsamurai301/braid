<script lang="ts">
  // The Repository view: Braid's git client beside the map (ADR-013).
  // Repo tabs, a toolbar with counts, the banner for an operation in
  // progress, the sidebar of refs, and history, local changes, blame, file
  // history, the reflog or a conflict in the main area. Loaded on first use.
  import Activity from '@lucide/svelte/icons/activity';
  import Archive from '@lucide/svelte/icons/archive';
  import Download from '@lucide/svelte/icons/download';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import GitBranch from '@lucide/svelte/icons/git-branch';
  import Plus from '@lucide/svelte/icons/plus';
  import RefreshCw from '@lucide/svelte/icons/refresh-cw';
  import History from '@lucide/svelte/icons/history';
  import Undo2 from '@lucide/svelte/icons/undo-2';
  import Upload from '@lucide/svelte/icons/upload';
  import { onMount, tick, untrack } from 'svelte';
  import { app } from '../app.svelte.ts';
  import * as act from './actions.ts';
  import { SPLIT } from './columns.ts';
  import { findActions, findThings } from './find.ts';
  import { repoKey, typing } from './keys.ts';
  import { addRepoMenu, toolbarMore } from './menus.ts';
  import { repo } from './store.svelte.ts';
  import { Tabs } from './tabs.svelte.ts';
  import { compareNote, opSentence, plural, pullLabel, pushLabel, runningCount, short, tabInfo } from './text.ts';
  import ActionDialog from './components/ActionDialog.svelte';
  import ActivityPanel from './components/ActivityPanel.svelte';
  import BlameView from './components/BlameView.svelte';
  import ChangesView from './components/ChangesView.svelte';
  import CommitDetails from './components/CommitDetails.svelte';
  import CommitList from './components/CommitList.svelte';
  import ConflictView from './components/ConflictView.svelte';
  import FileHistory from './components/FileHistory.svelte';
  import LfsLocks from './components/LfsLocks.svelte';
  import PullRequests from './components/PullRequests.svelte';
  import ReviewPanel from './components/ReviewPanel.svelte';
  import StatsView from './components/StatsView.svelte';
  import TagPanel from './components/TagPanel.svelte';
  import UndoPanel from './components/UndoPanel.svelte';
  import Menu from './components/Menu.svelte';
  import QuickLook from './components/QuickLook.svelte';
  import RangeView from './components/RangeView.svelte';
  import RebaseDialog from './components/RebaseDialog.svelte';
  import ReflogView from './components/ReflogView.svelte';
  import Sidebar from './components/Sidebar.svelte';

  let {
    tabs = new Tabs(),
  }: {
    /** Every repo's branch and changes, for the tabs. */
    tabs?: Tabs;
  } = $props();

  let showOutput = $state(false);
  const MODE_WORDS: Record<string, string> = {
    changes: 'local changes',
    history: 'history',
    file: 'file history',
    prs: 'pull requests',
    stats: 'statistics',
  };
  /** The commit list's share of the history column, 0.2 to 0.8. */
  const split = $derived(repo.split);

  const repos = $derived((app.workspace?.repos ?? []).filter((r) => !r.error));
  const st = $derived(repo.state);
  const up = $derived(st?.upstream ?? null);
  const running = $derived(runningCount(app.activities, app.repo));
  let flipped = $state(false);
  const ordered = $derived.by(() => {
    if (repo.picked.length !== 2 || !repo.log) return null;
    const order = new Map(repo.log.commits.map((c, i) => [c.sha, i]));
    const [a, b] = repo.picked as [string, string];
    // Older (further down the list) is the base, unless swapped.
    return (order.get(a) ?? 0) > (order.get(b) ?? 0) !== flipped ? { base: a, sha: b } : { base: b, sha: a };
  });
  $effect(() => {
    void repo.picked;
    flipped = false;
  });
  const compare = $derived(repo.compare);

  // The repo shown follows the app: first repo when none was picked.
  $effect(() => {
    const ws = app.ws;
    let id = app.repo;
    if (!ws) return;
    if (!id || !repos.some((r) => r.id === id)) {
      id = repos[0]?.id ?? null;
      if (id !== app.repo) app.repo = id;
    }
    if (id) repo.open(ws, id, app.repoWt);
  });

  // `g c` and `g h` from anywhere.
  $effect(() => {
    const want = app.repoIntent;
    if (!want) return;
    repo.mode = want;
    app.repoIntent = null;
  });

  // A commit picked somewhere else (a session's commits).
  $effect(() => {
    const sha = app.repoCommit;
    if (!sha || !repo.api) return;
    repo.showCommit(sha);
    app.repoCommit = null;
  });

  /** The stash picked in the graph: its changes need its own view, as its
   * untracked files are in no commit of the list. */
  const stashed = $derived(repo.stashAt(repo.selected));
  const movable = $derived(repo.picked.filter((s) => repo.stashAt(s) === null));

  const repoIds = $derived(repos.map((r) => r.id).join(' '));

  // Read them all when the view opens, when a repo joins or leaves, and
  // when the stream is back: changes made meanwhile sent no frame.
  $effect(() => {
    void repoIds;
    if (!app.ws || app.status !== 'open') return;
    void tabs.load(app.ws);
    untrack(() => repo.state && repo.pulse());
  });

  const ready = <T extends { run(): void }>(list: T[]): T[] => list.map((a) => ({ ...a, run: () => repo.when(a.run) }));

  // The palette's git actions, kept current.
  $effect(() => {
    app.repoActions = ready(act.actionList());
  });

  onMount(() => {
    void tick().then(() => document.querySelector<HTMLElement>('.commits [role="listbox"], .tree')?.focus());
    // Every frame, as it comes: going back to a repo reads it anyway, and
    // is no reason to read it once more for a frame seen before.
    const touched = (id: string): void => {
      tabs.touch(id);
      if (id === app.repo) repo.pulse();
    };
    app.repoListeners.add(touched);
    app.repoFind = { actions: (q) => ready(findActions(q)), things: findThings };
    return () => {
      app.repoListeners.delete(touched);
      tabs.stop();
      app.repoActions = [];
      app.repoFind = null;
      repo.menu = null;
      repo.dialog = null;
    };
  });

  function onKey(e: KeyboardEvent): void {
    if (e.defaultPrevented) return;
    // The second key of `g r`, `g m`, `g c` or `g h` belongs to the shell,
    // whichever window listener runs first.
    if (app.keys.waiting() || (e.key === 'g' && !typing(e.target))) return;
    if (app.palette || app.adding || repo.dialog || repo.rebase || repo.menu) return;
    if (e.key === 'Escape') {
      if (repo.quickLook) {
        repo.quickLook = null;
        e.preventDefault();
      } else if (repo.panel) {
        repo.panel = null;
        e.preventDefault();
      } else if (repo.activityOpen) {
        repo.activityOpen = false;
        e.preventDefault();
      }
      return;
    }
    if (typing(e.target)) return;
    const k = repoKey(e);
    if (!k) return;
    switch (k) {
      case 'undo':
        e.preventDefault();
        repo.when(() => void repo.undo());
        return;
      case 'message':
        e.preventDefault();
        act.focusMessage();
        return;
      case 'branch':
        e.preventDefault();
        repo.when(() => act.newBranch());
        return;
      case 'tag':
        e.preventDefault();
        repo.when(() => act.newTag());
        return;
      case 'merge':
        e.preventDefault();
        repo.when(() => act.merge());
        return;
      case 'rebase':
        e.preventDefault();
        repo.when(() => act.rebaseOnto());
        return;
      case 'fetch':
        e.preventDefault();
        repo.when(() => act.fetch());
        return;
      case 'pull':
        e.preventDefault();
        repo.when(() => act.pull());
        return;
      case 'push':
        e.preventDefault();
        repo.when(() => act.push());
        return;
      case 'search':
        e.preventDefault();
        repo.mode = 'history';
        void tick().then(() => document.getElementById('commit-search')?.focus());
        return;
      // s, u, x, n and N belong to the focused list or diff.
      default:
        return;
    }
  }

  function tabKey(e: KeyboardEvent, i: number): void {
    const n = repos.length;
    let j = -1;
    if (e.key === 'ArrowRight') j = (i + 1) % n;
    else if (e.key === 'ArrowLeft') j = (i - 1 + n) % n;
    else if (e.key === 'Home') j = 0;
    else if (e.key === 'End') j = n - 1;
    if (j < 0) return;
    e.preventDefault();
    const r = repos[j];
    if (r) {
      app.openRepo(r.id);
      void tick().then(() => document.getElementById(`tab-${r.id}`)?.focus());
    }
  }

  function startResize(e: PointerEvent): void {
    const col = (e.currentTarget as HTMLElement).parentElement;
    if (!col) return;
    const box = col.getBoundingClientRect();
    const target = e.currentTarget as HTMLElement;
    target.setPointerCapture(e.pointerId);
    const moveTo = (ev: PointerEvent): void => {
      repo.setSplit((ev.clientY - box.top) / box.height);
    };
    const stop = (): void => {
      target.removeEventListener('pointermove', moveTo);
      target.removeEventListener('pointerup', stop);
    };
    target.addEventListener('pointermove', moveTo);
    target.addEventListener('pointerup', stop);
  }

  function resizeKey(e: KeyboardEvent): void {
    if (e.key === 'ArrowUp') repo.setSplit(split - 0.05);
    else if (e.key === 'ArrowDown') repo.setSplit(split + 0.05);
    else if (e.key === 'Home') repo.setSplit(SPLIT.min);
    else if (e.key === 'End') repo.setSplit(SPLIT.max);
    else return;
    e.preventDefault();
  }
</script>

<svelte:window onkeydown={onKey} onfocus={() => repo.pulse(['state', 'status'])} />

<div class="repo-view" style:top="{app.bannerRoom}px">
  <div class="tabs">
    <div class="list" role="tablist" aria-label="Repos in this workspace">
      {#each repos as r, i (r.id)}
        {@const on = r.id === app.repo}
        {@const tab = tabInfo(on && st ? { state: st, files: repo.files.length } : null, tabs.briefs[r.id], r.branch)}
        <button
          id="tab-{r.id}"
          role="tab"
          aria-selected={on}
          tabindex={on ? 0 : -1}
          class:on
          onclick={() => app.openRepo(r.id)}
          onkeydown={(e) => tabKey(e, i)}
        >
          <span class="tname">{r.name}</span>
          {#if tab.branch}<span class="tbranch">{tab.branch}</span>{/if}
          {#if on && app.repoWt}<span class="twt">worktree</span>{/if}
          {#if tab.changed}
            <span class="tdot" title={plural(tab.changed, 'uncommitted change')}></span>
            <span class="sr-only">, {plural(tab.changed, 'uncommitted change')}</span>
          {/if}
        </button>
      {/each}
    </div>
    <button
      class="bd-btn bd-btn--sm bd-btn--ghost add"
      aria-label="Add a repo"
      aria-haspopup="menu"
      title="Clone or create a repo"
      onclick={(e) => repo.openMenu('Add a repo', addRepoMenu(), e.currentTarget)}
    >
      <Plus size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>
    <span class="grow"></span>
    <div class="toolbar" role="toolbar" aria-label="Git actions">
      <span class="views" role="group" aria-label="Show">
        <button
          class="bd-btn bd-btn--sm bd-btn--ghost"
          aria-pressed={repo.mode === 'changes'}
          aria-keyshortcuts="g c"
          title="Local changes (g c)"
          onclick={() => (repo.mode = 'changes')}
        >
          Changes{#if repo.files.length}<span class="count">{repo.files.length}</span>{/if}
        </button>
        <button
          class="bd-btn bd-btn--sm bd-btn--ghost"
          aria-pressed={repo.mode === 'history'}
          aria-keyshortcuts="g h"
          title="All commits (g h)"
          onclick={() => (repo.mode = 'history')}
        >
          Commits
        </button>
      </span>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" title="Fetch (F)" aria-keyshortcuts="f" onclick={() => repo.when(() => act.fetch())}>
        <RefreshCw size={16} strokeWidth={1.5} aria-hidden="true" />
        Fetch
      </button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" title={pullLabel(up?.behind ?? 0, up?.name ?? null)} aria-keyshortcuts="l" onclick={() => repo.when(() => act.pull())}>
        <Download size={16} strokeWidth={1.5} aria-hidden="true" />
        Pull{#if up?.behind}<span class="count">{up.behind}</span>{/if}
      </button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" title={pushLabel(up?.ahead ?? 0, up?.name ?? null)} aria-keyshortcuts="p" onclick={() => repo.when(() => act.push())}>
        <Upload size={16} strokeWidth={1.5} aria-hidden="true" />
        Push{#if up?.ahead}<span class="count">{up.ahead}</span>{/if}
      </button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" title="New branch (B)" aria-keyshortcuts="b" onclick={() => repo.when(() => act.newBranch())}>
        <GitBranch size={16} strokeWidth={1.5} aria-hidden="true" />
        Branch
      </button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" title="Stash changes" onclick={() => repo.when(() => act.stashPush())}>
        <Archive size={16} strokeWidth={1.5} aria-hidden="true" />
        Stash
      </button>
      <button class="bd-btn bd-btn--sm bd-btn--ghost" title="Undo the last git action (⌘Z)" aria-keyshortcuts="Meta+Z Control+Z" onclick={() => repo.when(() => void repo.undo())}>
        <Undo2 size={16} strokeWidth={1.5} aria-hidden="true" />
        Undo
      </button>
      <button
        class="bd-btn bd-btn--sm bd-btn--ghost"
        aria-label="What can be undone"
        aria-pressed={repo.panel?.kind === 'undo'}
        title="What can be undone"
        onclick={() => (repo.panel = repo.panel?.kind === 'undo' ? null : { kind: 'undo' })}
      >
        <History size={16} strokeWidth={1.5} aria-hidden="true" />
      </button>
      <button
        class="bd-btn bd-btn--sm bd-btn--ghost"
        aria-pressed={repo.activityOpen}
        title="Git activity"
        onclick={() => (repo.activityOpen = !repo.activityOpen)}
      >
        <Activity size={16} strokeWidth={1.5} aria-hidden="true" />
        Activity{#if running}<span class="count">{running}</span>{/if}
      </button>
      <button
        class="bd-btn bd-btn--sm bd-btn--ghost"
        aria-haspopup="menu"
        title="Pull requests, statistics, fetch all repos, open in, commands, Git Flow, LFS"
        onclick={(e) => repo.openMenu('More', toolbarMore(), e.currentTarget)}
      >
        <Ellipsis size={16} strokeWidth={1.5} aria-hidden="true" />
        More
      </button>
    </div>
  </div>

  {#if st?.op}
    <div class="banner" role="status">
      <span class="what">{opSentence(st)}</span>
      {#if st.op.kind === 'bisect'}
        {@const found = st.op.onto}
        {#if found}
          <button class="bd-btn bd-btn--sm" onclick={() => repo.showCommit(found)}>Show {short(found)}</button>
        {:else if !st.op.total && !st.op.waits_for}
          <button class="bd-btn bd-btn--sm" onclick={() => act.bisect('good')}>Good</button>
          <button class="bd-btn bd-btn--sm" onclick={() => act.bisect('bad')}>Bad</button>
          <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => act.bisect('skip')}>Skip</button>
        {/if}
        <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => act.bisect('reset')}>Stop bisecting</button>
      {:else}
        {#if st.counts.conflicted}
          <button class="bd-btn bd-btn--sm" onclick={() => (repo.mode = 'changes')}>Resolve {plural(st.counts.conflicted, 'conflict')}</button>
        {/if}
        <button class="bd-btn bd-btn--sm bd-btn--primary" aria-disabled={st.counts.conflicted ? 'true' : undefined} onclick={() => act.op('continue')}>
          Continue
        </button>
        {#if st.op.kind !== 'merge'}<button class="bd-btn bd-btn--sm" onclick={() => act.op('skip')}>Skip this commit</button>{/if}
        <button class="bd-btn bd-btn--sm bd-btn--danger" onclick={() => act.op('abort')}>Abort</button>
      {/if}
    </div>
  {/if}

  <div class="body">
    {#if !repos.length}
      <div class="empty">
        <p>This workspace has no repos Braid can read.</p>
        <button class="bd-btn" aria-haspopup="menu" onclick={(e) => repo.openMenu('Add a repo', addRepoMenu(), e.currentTarget)}>Clone or create one</button>
      </div>
    {:else}
      <Sidebar />
      <main class="main" aria-label="{repo.repoName}: {MODE_WORDS[repo.mode] ?? repo.mode}">
        {#if repo.mode === 'changes'}
          <ChangesView />
        {:else if repo.mode === 'conflict' && repo.path}
          {#key repo.path}<ConflictView path={repo.path} />{/key}
        {:else if repo.mode === 'blame' && repo.path}
          <BlameView path={repo.path} rev={repo.rev} />
        {:else if repo.mode === 'file' && repo.path}
          {#key repo.path}<FileHistory path={repo.path} />{/key}
        {:else if repo.mode === 'reflog'}
          <ReflogView />
        {:else if repo.mode === 'stash' && repo.stash !== null}
          {#key repo.stash}<RangeView stash={repo.stash} />{/key}
        {:else if repo.mode === 'prs'}
          <PullRequests />
        {:else if repo.mode === 'stats'}
          <StatsView />
        {:else}
          <div class="history" style:grid-template-rows="minmax(0, {split}fr) auto minmax(0, {1 - split}fr)">
            <CommitList />
            <!-- A focusable separator is a widget (WAI-ARIA window splitter). -->
            <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
            <div
              class="resizer"
              role="separator"
              aria-orientation="horizontal"
              aria-label="Resize the commit list"
              aria-valuemin={SPLIT.min * 100}
              aria-valuemax={SPLIT.max * 100}
              aria-valuenow={Math.round(split * 100)}
              tabindex="0"
              onpointerdown={startResize}
              onkeydown={resizeKey}
              ondblclick={() => repo.setSplit(SPLIT.usual)}
            ></div>
            {#if compare}
              {#key `${compare.from.name}..${compare.to?.name}`}
                <RangeView
                  base={compare.from.sha}
                  sha={compare.to?.sha ?? null}
                  disk={!compare.to}
                  names={{ base: compare.from.name, sha: compare.to?.name ?? 'working tree' }}
                  note={compareNote(compare)}
                  onswap={compare.to ? () => repo.swapCompare() : undefined}
                  onstop={() => (repo.compare = null)}
                />
              {/key}
            {:else if ordered}
              {#key `${ordered.base}..${ordered.sha}`}
                <RangeView
                  base={ordered.base}
                  sha={ordered.sha}
                  onswap={() => (flipped = !flipped)}
                  onstop={() => (repo.picked = repo.selected ? [repo.selected] : [])}
                />
              {/key}
            {:else if repo.picked.length > 2}
              <div class="multi">
                <h2>{plural(movable.length, 'commit')} picked</h2>
                <p>Cherry-pick or revert them together, oldest first.</p>
                <div class="acts">
                  <button class="bd-btn" onclick={() => act.cherryPick(movable)}>
                    Cherry-pick {plural(movable.length, 'commit')} onto {st?.head.branch ?? 'HEAD'}
                  </button>
                  <button class="bd-btn" onclick={() => act.revert(movable)}>Revert {plural(movable.length, 'commit')}</button>
                </div>
              </div>
            {:else if stashed !== null}
              {#key stashed}<RangeView stash={stashed} />{/key}
            {:else if repo.selected}
              {#key repo.selected}<CommitDetails sha={repo.selected} />{/key}
            {:else}
              <p class="empty">Pick a commit to see its changes. Arrows move, Space looks, Enter opens.</p>
            {/if}
          </div>
        {/if}
      </main>
    {/if}
    {#if repo.quickLook}<QuickLook sha={repo.quickLook} />{/if}
    {#if repo.activityOpen}<ActivityPanel />{/if}
    {#if repo.panel?.kind === 'locks'}<LfsLocks />{/if}
    {#if repo.panel?.kind === 'undo'}<UndoPanel />{/if}
    {#if repo.panel?.kind === 'tag'}<TagPanel name={repo.panel.name} />{/if}
    {#if repo.panel?.kind === 'review'}
      <ReviewPanel title={repo.panel.title} text={repo.panel.text} error={repo.panel.error} activity={repo.panel.activity} />
    {/if}
  </div>

  <footer class="status">
    {#if repo.problem}
      <div class="problem" role="alert">
        <span>{repo.problem.message}</span>
        {#if repo.problem.output}
          <button class="bd-btn bd-btn--sm bd-btn--ghost" aria-expanded={showOutput} onclick={() => (showOutput = !showOutput)}>
            {showOutput ? 'Hide' : 'Show'} what git said
          </button>
        {/if}
        <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => (repo.problem = null)}>Dismiss</button>
        {#if showOutput && repo.problem.output}<pre>{repo.problem.output}</pre>{/if}
      </div>
    {/if}
    <span class="line" role="status" aria-live="polite">
      {#if repo.busy}Running: {repo.busy}…{:else if repo.notice}{repo.notice}{:else if repo.loadError}{repo.loadError}{/if}
    </span>
  </footer>
</div>

<Menu />
{#if repo.dialog}<ActionDialog spec={repo.dialog} />{/if}
{#if repo.rebase}<RebaseDialog onto={repo.rebase.onto} label={repo.rebase.label} moveBranches={repo.rebase.moveBranches} />{/if}

<style>
  /* Syntax, monochrome by design: weight, ink levels and italics only. */
  :global(.tk-kw) {
    font-weight: 600;
    color: var(--ink);
  }
  :global(.tk-str) {
    color: var(--ink-muted);
  }
  :global(.tk-com) {
    color: var(--ink-faint);
    font-style: italic;
  }
  :global(.tk-num) {
    color: var(--ink);
    font-variant-numeric: tabular-nums;
  }
  /* A column, not fixed grid rows: the optional parts above come and go,
     and the main area must take the free space either way. */
  .repo-view {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    background: var(--surface);
    z-index: 5;
  }
  .tabs {
    display: flex;
    align-items: stretch;
    gap: 1px;
    min-width: 0;
    background: var(--surface-sunken);
    border-bottom: 1px solid var(--line);
    overflow-x: auto;
    scrollbar-width: none;
  }
  .list {
    flex: none;
    display: flex;
    gap: 1px;
  }
  [role='tab'] {
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--space-2);
    max-width: 280px;
    height: 36px;
    padding: 0 var(--space-3);
    border: 0;
    border-right: 1px solid var(--line);
    background: transparent;
    color: var(--ink-muted);
    font: var(--body-sm);
    cursor: pointer;
  }
  [role='tab']:hover {
    color: var(--ink);
    background: var(--surface);
  }
  [role='tab'].on {
    color: var(--ink);
    background: var(--surface-raised);
    box-shadow: inset 0 -2px 0 var(--ink);
  }
  [role='tab']:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: -2px;
  }
  .tname {
    font: var(--title-weight) var(--body-sm-size) / var(--body-sm-line) var(--font-display);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tbranch {
    font: var(--code-sm);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .twt {
    font: var(--eyebrow);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-sm);
    padding: 0 3px;
  }
  .tdot {
    flex: none;
    width: 7px;
    height: 7px;
    border-radius: var(--radius-pill);
    background: var(--ink-muted);
  }
  .add {
    flex: none;
    align-self: center;
    margin: 0 var(--space-1);
  }
  .grow {
    flex: 1;
  }
  .toolbar {
    flex: none;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 0 var(--space-2);
  }
  .toolbar .bd-btn {
    color: var(--ink);
  }
  .toolbar .bd-btn[aria-pressed='true'] {
    background: var(--accent-soft);
  }
  .views {
    display: inline-flex;
    gap: 2px;
    margin-right: var(--space-2);
    padding-right: var(--space-2);
    border-right: 1px solid var(--line);
  }
  @media (max-width: 900px) {
    .views .bd-btn {
      font: var(--label) !important;
    }
  }
  .count {
    font: var(--code-sm);
    color: var(--ink-muted);
    margin-left: 2px;
  }
  .banner {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-4);
    background: color-mix(in srgb, var(--warn) 14%, var(--surface-raised));
    border-bottom: 1px solid var(--warn);
    font: var(--body-sm);
  }
  .banner .what {
    flex: 1;
    min-width: 200px;
    font-weight: 600;
  }
  .banner [aria-disabled='true'] {
    opacity: 0.55;
  }
  .body {
    position: relative;
    flex: 1;
    display: grid;
    grid-template-columns: minmax(200px, 260px) minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    min-height: 0;
  }
  .main {
    display: grid;
    grid-template-rows: minmax(0, 1fr);
    min-height: 0;
    min-width: 0;
  }
  .history {
    display: grid;
    min-height: 0;
  }
  .resizer {
    height: 6px;
    cursor: row-resize;
    background: var(--line);
    border-top: 2px solid var(--surface);
    border-bottom: 2px solid var(--surface);
  }
  .resizer:focus-visible {
    outline: none;
    background: var(--accent);
  }
  .multi {
    padding: var(--space-5);
    background: var(--surface-raised);
  }
  .multi h2 {
    margin: 0 0 var(--space-2);
    font: var(--heading);
  }
  .multi p {
    margin: 0 0 var(--space-3);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .empty {
    margin: var(--space-6);
    font: var(--body-sm);
    color: var(--ink-muted);
    text-align: center;
  }
  .status {
    display: grid;
    border-top: 1px solid var(--line);
    background: var(--surface-raised);
    font: var(--body-sm);
  }
  .line {
    min-height: 24px;
    padding: 2px var(--space-4);
    color: var(--ink-muted);
  }
  .problem {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-4);
    color: var(--crit);
    border-bottom: 1px solid var(--line);
  }
  .problem span {
    flex: 1;
    min-width: 200px;
  }
  .problem pre {
    flex-basis: 100%;
    margin: 0;
    max-height: 160px;
    overflow: auto;
    font: var(--code-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    padding: var(--space-2);
    border-radius: var(--radius-sm);
    white-space: pre-wrap;
  }
  @media (max-width: 900px) {
    .body {
      grid-template-columns: minmax(0, 1fr);
    }
    .body > :global(.side) {
      display: none;
    }
    .toolbar .bd-btn {
      font-size: 0;
      gap: 0;
    }
    .toolbar .count {
      font: var(--code-sm);
    }
  }
</style>
