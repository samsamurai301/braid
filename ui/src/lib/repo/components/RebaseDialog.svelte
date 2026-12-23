<script lang="ts">
  // Interactive rebase: the commits after `onto`, oldest first as git
  // applies them. Reorder with Alt and the arrows or by dragging, set an
  // action per commit with its letter, for several picked ones at once too,
  // write new messages, and see what the branch will look like before
  // anything runs.
  import Check from '@lucide/svelte/icons/check';
  import GripVertical from '@lucide/svelte/icons/grip-vertical';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import { tick } from 'svelte';
  import { failure } from '../api.ts';
  import { predictor } from '../predict.svelte.ts';
  import {
    ACTIONS,
    acted,
    dropAt,
    foreseen,
    initialRows,
    nudge,
    pickOnly,
    pickTo,
    pickToo,
    planBody,
    planKey,
    preview,
    problems,
    setActions,
    setMessage,
    squashTogether,
    startPlan,
    worthwhile,
    type Plan,
    type PlanRow,
  } from '../rebase.ts';
  import { repo } from '../store.svelte.ts';
  import { plural, short } from '../text.ts';

  let { onto, label, moveBranches = false }: { onto: string | null; label: string; moveBranches?: boolean } = $props();

  let dialog = $state<HTMLDialogElement>();
  let plan = $state.raw<Plan>(startPlan([]));
  let original = $state<PlanRow[]>([]);
  let ontoSha = $state('');
  let moves = $state(false);
  let error = $state<string | null>(null);
  let loading = $state(true);
  let autostash = $state(true);
  let updateRefs = $state(false);
  let running = $state(false);
  let stopping = $state(false);
  let dragging = $state<number | null>(null);
  let from: HTMLElement | null = null;

  const rows = $derived(plan.rows);
  const picked = $derived(plan.picked);
  const alike = $derived(new Set(rows.filter((r) => picked.includes(r.sha)).map((r) => r.action)));
  const issues = $derived(problems(rows));
  const result = $derived(preview(rows));
  const branch = $derived(repo.state?.head.branch ?? 'HEAD');
  const ready = $derived(!issues.length && worthwhile(rows, original, moves));
  const others = $derived(rows.flatMap((r) => r.branches));

  $effect(() => {
    const api = repo.api;
    const target = onto;
    from = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    void tick().then(() => {
      if (dialog && !dialog.open) dialog.showModal();
    });
    if (!api) return;
    predictor.reset();
    loading = true;
    error = null;
    api
      .rebasePlan(target)
      .then((p) => {
        plan = startPlan(initialRows(p, repo.refs?.branches ?? []));
        updateRefs = moveBranches;
        original = rows;
        ontoSha = p.onto;
        moves = p.moves;
        loading = false;
        void tick().then(focusRow);
      })
      .catch((e: unknown) => {
        error = failure(e).message;
        loading = false;
      });
  });

  function close(): void {
    if (dialog?.open) dialog.close();
    repo.rebase = null;
    queueMicrotask(() => {
      if (from?.isConnected) from.focus();
    });
  }

  /** Cancel, or Escape: closes, or stops git first when it's running. */
  function cancel(): void {
    if (!running) close();
    else if (!stopping) {
      stopping = true;
      void repo.cancel();
    }
  }

  function focusRow(): void {
    dialog?.querySelector<HTMLElement>(`[data-row="${plan.at}"]`)?.focus();
  }

  const onControl = (e: Event): boolean => e.target instanceof HTMLTextAreaElement || e.target instanceof HTMLSelectElement;

  function onRowClick(e: MouseEvent, i: number): void {
    if (onControl(e)) return;
    plan = e.shiftKey ? pickTo(plan, i) : e.metaKey || e.ctrlKey ? pickToo(plan, i) : pickOnly(plan, i);
  }

  function onRowKey(e: KeyboardEvent): void {
    if (onControl(e)) return;
    const next = planKey(plan, e);
    if (!next) return;
    e.preventDefault();
    plan = next;
    void tick().then(focusRow);
  }

  async function run(): Promise<void> {
    if (!ready || running) return;
    running = true;
    const what = plural(rows.length, 'commit');
    try {
      const r = await repo.write(
        'Interactive rebase',
        'rebase',
        planBody(ontoSha || onto, rows, autostash, updateRefs),
        `Rebased ${what} of ${branch}.`,
      );
      if (r || repo.state?.op) close();
    } finally {
      running = false;
      stopping = false;
    }
  }
</script>

<dialog
  bind:this={dialog}
  aria-labelledby="rb-title"
  oncancel={(e) => {
    e.preventDefault();
    cancel();
  }}
>
  <div class="wrap">
    <header>
      <h2 id="rb-title">Edit the commits of {branch} {onto ? `after ${label}` : 'from the first one'}</h2>
      <p class="sub">Oldest first, as git applies them. Alt and the arrows move a commit; P, R, E, S, F and D set its action. Space, or Shift and the arrows, picks several for either.</p>
    </header>
    <div class="mid">
    {#if loading}
      <p class="msg">Loading the commits…</p>
    {:else if error}
      <p class="msg err" role="alert">{error}</p>
    {:else if !rows.length}
      <p class="msg">There are no commits {onto ? `after ${label} ` : ''}on {branch}.</p>
    {:else}
      <div class="cols">
        <div class="left">
        <ol class="plan" aria-label="Commits to replay">
          {#each rows as r, i (r.sha)}
            <!-- Rows take focus to be moved by keyboard; their controls stay native. -->
            <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
            <li
              data-row={i}
              tabindex={i === plan.at ? 0 : -1}
              class:drop={r.action === 'drop'}
              class:fold={r.action === 'squash' || r.action === 'fixup'}
              class:picked={picked.includes(r.sha)}
              class:over={dragging !== null && !acted(plan, dragging).includes(r.sha)}
              aria-label="{r.action} {short(r.sha)} {r.subject}{picked.includes(r.sha) ? ', picked' : ''}"
              draggable="true"
              ondragstart={(e) => {
                dragging = i;
                e.dataTransfer?.setData('text/plain', r.sha);
              }}
              ondragover={(e) => e.preventDefault()}
              ondrop={(e) => {
                e.preventDefault();
                if (dragging !== null) plan = dropAt(plan, dragging, i);
                dragging = null;
              }}
              ondragend={() => (dragging = null)}
              onfocus={() => (plan = { ...plan, at: i })}
              onclick={(e) => onRowClick(e, i)}
              onkeydown={onRowKey}
            >
              <span class="grip" aria-hidden="true"><GripVertical size={16} strokeWidth={1.5} /></span>
              <select
                aria-label="Action for {short(r.sha)}"
                value={r.action}
                onchange={(e) => (plan = setActions(plan, acted(plan, i), e.currentTarget.value as PlanRow['action']))}
              >
                {#each ACTIONS as a (a.id)}<option value={a.id} title={a.help}>{a.label}</option>{/each}
              </select>
              <span class="sha">{short(r.sha)}</span>
              <span class="subject">
                {#each r.branches as b (b)}<span class="bd-badge">{b}</span>{/each}
                {r.subject}
              </span>
              {#if r.action === 'reword' || r.action === 'squash'}
                <textarea
                  rows="2"
                  aria-label="New message for {short(r.sha)}"
                  placeholder={r.action === 'reword' ? r.subject : 'Message for the combined commit (empty keeps both)'}
                  value={r.message ?? ''}
                  oninput={(e) => (plan = { ...plan, rows: setMessage(rows, i, e.currentTarget.value || null) })}
                ></textarea>
              {/if}
            </li>
          {/each}
        </ol>
        {#if picked.length}
          <div class="picks" role="group" aria-label="What’s picked">
            <span role="status">{plural(picked.length, 'commit')} picked</span>
            <select
              aria-label="Action for the picked commits"
              value={alike.size === 1 ? [...alike][0] : ''}
              onchange={(e) => (plan = setActions(plan, picked, e.currentTarget.value as PlanRow['action']))}
            >
              <option value="" disabled>Set to…</option>
              {#each ACTIONS as a (a.id)}<option value={a.id} title={a.help}>{a.label}</option>{/each}
            </select>
            {#if picked.length > 1}
              <button class="bd-btn bd-btn--sm" title="The others move up to the oldest and fold into it" onclick={() => (plan = squashTogether(plan, picked))}>Squash together</button>
            {/if}
            <button class="bd-btn bd-btn--sm" onclick={() => (plan = nudge(plan, picked, -1))}>Move up</button>
            <button class="bd-btn bd-btn--sm" onclick={() => (plan = nudge(plan, picked, 1))}>Move down</button>
            <button
              class="bd-btn bd-btn--sm bd-btn--ghost"
              onclick={() => {
                plan = { ...plan, picked: [] };
                void tick().then(focusRow);
              }}>Clear</button
            >
          </div>
        {/if}
        </div>
        <aside class="preview" aria-label="Result">
          <h3>After the rebase</h3>
          <ol>
            {#each result as c, i (i)}
              <li>
                <span class="subject">{c.subject}</span>
                {#if c.from.length > 1}<span class="faint">{plural(c.from.length, 'commit')} folded</span>{/if}
                {#if c.stops}<span class="faint">stops to edit</span>{/if}
                {#if updateRefs && c.branches.length}<span class="faint">{c.branches.join(', ')} moves here</span>{/if}
              </li>
            {:else}
              <li class="faint">No commits left.</li>
            {/each}
          </ol>
        </aside>
      </div>
      {#each issues as why (why)}<p class="msg err" role="alert">{why}</p>{/each}
      {@const expected = predictor.note(ready ? foreseen(ontoSha || onto, rows) : null, onto ? label : null, branch)}
      {#if expected}
        <p class="msg expect" class:warn={predictor.tone === 'warn'} role="status">
          {#if predictor.tone === 'warn'}<TriangleAlert size={16} strokeWidth={1.5} aria-hidden="true" />{:else if predictor.tone === 'ok'}<Check
              size={16}
              strokeWidth={1.5}
              aria-hidden="true"
            />{/if}
          <span>{expected}</span>
        </p>
      {/if}
    {/if}
    {#if repo.problem}<p class="msg err" role="alert">{repo.problem.message}</p>{/if}
    </div>
    <footer>
      <label><input type="checkbox" bind:checked={autostash} /> Stash local changes first</label>
      {#if others.length}
        <label title={others.join(', ')}>
          <input type="checkbox" bind:checked={updateRefs} />
          Move {others.length === 1 ? others[0] : plural(others.length, 'other branch', 'other branches')} along
        </label>
      {/if}
      <span class="grow"></span>
      <button class="bd-btn bd-btn--ghost" aria-disabled={stopping ? 'true' : undefined} onclick={cancel}>
        {stopping ? 'Stopping…' : running ? 'Stop' : 'Cancel'}
      </button>
      <button
        class="bd-btn bd-btn--primary"
        aria-disabled={!ready || running ? 'true' : undefined}
        onclick={() => void run()}
      >
        {running ? 'Rebasing…' : `Rebase ${plural(rows.length, 'commit')}`}
      </button>
    </footer>
  </div>
</dialog>

<style>
  dialog {
    width: min(980px, calc(100vw - 2 * var(--space-4)));
    height: min(680px, calc(100vh - 2 * var(--space-6)));
    padding: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    background: var(--surface-raised);
    color: var(--ink);
    box-shadow: var(--shadow-pop);
  }
  dialog::backdrop {
    background: color-mix(in srgb, var(--surface-sunken) 60%, transparent);
  }
  .wrap {
    height: 100%;
    display: flex;
    flex-direction: column;
  }
  header {
    padding: var(--space-4) var(--space-5) var(--space-2);
  }
  h2 {
    margin: 0;
    font: var(--heading);
  }
  .sub {
    margin: var(--space-1) 0 0;
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .mid {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .cols {
    flex: 1;
    display: grid;
    grid-template-columns: minmax(0, 1fr) 280px;
    min-height: 0;
    border-top: 1px solid var(--line);
    border-bottom: 1px solid var(--line);
  }
  .left {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .plan {
    flex: 1;
    min-height: 0;
    list-style: none;
    margin: 0;
    padding: var(--space-2);
    overflow: auto;
    display: grid;
    gap: var(--space-1);
    align-content: start;
  }
  .plan li {
    display: grid;
    grid-template-columns: 20px 110px 64px minmax(0, 1fr);
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    font: var(--body-sm);
    outline: none;
    user-select: none;
  }
  .plan li.picked {
    background: var(--accent-soft);
    border-color: var(--accent);
  }
  .plan li:focus-visible {
    box-shadow: 0 0 0 var(--stroke-strong) var(--accent);
  }
  .plan li.over {
    border-style: dashed;
  }
  .plan li.drop .subject {
    text-decoration: line-through;
    color: var(--ink-muted);
  }
  .plan li.fold {
    margin-left: var(--space-5);
  }
  .picks {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-top: 1px solid var(--line);
    font: var(--body-sm);
  }
  .picks span {
    flex: 1;
  }
  .grip {
    color: var(--ink-muted);
    cursor: grab;
    display: grid;
  }
  select {
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    height: 26px;
  }
  .sha {
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .subject {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  textarea {
    grid-column: 2 / -1;
    user-select: text;
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    padding: var(--space-1) var(--space-2);
    resize: vertical;
  }
  .preview {
    border-left: 1px solid var(--line);
    padding: var(--space-3);
    overflow: auto;
    background: var(--surface);
  }
  h3 {
    margin: 0 0 var(--space-2);
    font: var(--label);
    color: var(--ink-muted);
  }
  .preview ol {
    margin: 0;
    padding-left: var(--space-4);
    display: grid;
    gap: var(--space-1);
    font: var(--body-sm);
  }
  .preview li {
    display: grid;
  }
  .faint {
    color: var(--ink-muted);
    font: var(--body-sm);
  }
  footer {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-5);
    font: var(--body-sm);
  }
  footer input {
    accent-color: var(--accent);
  }
  .grow {
    flex: 1;
  }
  [aria-disabled='true'] {
    opacity: 0.55;
    cursor: default;
  }
  .msg {
    margin: var(--space-3) var(--space-5);
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .err {
    color: var(--crit);
  }
  .expect {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    color: var(--ink);
  }
  .expect.warn {
    color: var(--warn);
  }
  .expect :global(svg) {
    flex: none;
    margin-top: 2px;
  }
</style>
