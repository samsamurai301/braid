<script lang="ts">
  import X from '@lucide/svelte/icons/x';
  import { onMount, tick } from 'svelte';
  import {
    context,
    duration,
    fleetOrder,
    inboxOrder,
    markerClass,
    needs,
    stateLabel,
    title,
  } from '../agents.ts';
  import { ApiError } from '../api.ts';
  import { app, type AgentsTab } from '../app.svelte.ts';
  import { formatNumber } from '../format.ts';
  import type { Session } from '../types.ts';
  import WorktreesTab from './WorktreesTab.svelte';

  let now = $state(Date.now());
  /** What happened after "Jump to session", per session. */
  let notes = $state<Record<string, string>>({});

  const inbox = $derived(inboxOrder(app.sessions));
  const fleet = $derived(fleetOrder(app.sessions));
  const tabs = $derived<{ id: AgentsTab; label: string; n: number }[]>([
    { id: 'inbox', label: 'Inbox', n: inbox.length },
    { id: 'fleet', label: 'Fleet', n: fleet.length },
    { id: 'worktrees', label: 'Worktrees', n: app.worktrees.filter((w) => !w.parked).length },
  ]);

  let panel: HTMLElement;

  /** The selected tab: where focus goes when the panel opens. */
  function focusTab(): void {
    panel?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.focus();
  }

  onMount(() => {
    const t = setInterval(() => (now = Date.now()), 30_000);
    // Opening moves focus in, closing gives it back to where it came from
    // (the toggle, a marker, the map), so the keyboard never lands on <body>.
    const from = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    focusTab();
    return () => {
      clearInterval(t);
      const lost = () =>
        !document.activeElement || document.activeElement === document.body || panel?.contains(document.activeElement);
      queueMicrotask(() => {
        if (!lost()) return;
        const back = from?.isConnected ? from : document.querySelector<HTMLElement>('.map');
        back?.focus();
      });
    };
  });

  /** What to say when braidd answered with an error, or didn't answer. */
  function failure(e: unknown): string {
    return e instanceof ApiError ? e.message : 'Can’t reach braidd. Is it running?';
  }

  async function jump(s: Session): Promise<void> {
    try {
      const r = await app.jump(s.id);
      notes[s.id] = r.focused ? r.message : `${r.message} It runs in ${r.cwd}.`;
    } catch (e) {
      notes[s.id] = failure(e);
    }
  }

  async function seen(s: Session): Promise<void> {
    const at = inbox.findIndex((x) => x.id === s.id);
    try {
      await app.seen(s.id);
    } catch (e) {
      notes[s.id] = failure(e);
      return;
    }
    // The row is gone; keep focus on the next one (or the tab).
    await tick();
    const rows = panel?.querySelectorAll<HTMLElement>('.item');
    const next = rows?.[Math.min(at, rows.length - 1)]?.querySelector<HTMLElement>('button');
    if (next) next.focus();
    else focusTab();
  }

  function tabKey(e: KeyboardEvent): void {
    const ids = tabs.map((t) => t.id);
    const i = ids.indexOf(app.agentsTab);
    const to: Record<string, number> = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: ids.length - 1 };
    const next = to[e.key];
    if (next === undefined) return;
    e.preventDefault();
    app.agentsTab = ids[(next + ids.length) % ids.length] ?? 'inbox';
    void tick().then(focusTab);
  }

  function badge(s: Session): string {
    return s.state === 'waiting' ? 'bd-badge bd-badge--warn' : 'bd-badge';
  }
</script>

<aside class="agents" aria-label="Agents" bind:this={panel}>
  <header>
    <div class="tabs" role="tablist" aria-label="Agents">
      {#each tabs as t (t.id)}
        <button
          id="agents-tab-{t.id}"
          class="tab"
          role="tab"
          aria-selected={app.agentsTab === t.id}
          aria-controls={app.agentsTab === t.id ? `agents-panel-${t.id}` : undefined}
          tabindex={app.agentsTab === t.id ? 0 : -1}
          onclick={() => (app.agentsTab = t.id)}
          onkeydown={tabKey}
        >
          {t.label}
          <span class="count">{formatNumber(t.n)}</span>
        </button>
      {/each}
    </div>
    <button
      class="close bd-btn bd-btn--ghost bd-btn--sm"
      aria-label="Close agents"
      title="Close (A)"
      onclick={() => (app.agents = false)}
    >
      <X size={16} strokeWidth={1.5} aria-hidden="true" />
    </button>
  </header>

  {#if app.agentsTab === 'inbox'}
    <div id="agents-panel-inbox" role="tabpanel" aria-labelledby="agents-tab-inbox" class="body">
      {#if inbox.length === 0}
        <p class="empty">Nothing waiting on you.</p>
      {:else}
        <ul class="list">
          {#each inbox as s (s.id)}
            <li class="bd-inbox item" class:picked={app.session === s.id}>
              <span class={markerClass(s)} aria-hidden="true">{s.monogram}</span>
              <strong>{needs(s)}</strong>
              <span class="bd-ctx">{title(s)} · {context(s)}</span>
              <div class="bd-actions">
                <button class="bd-btn bd-btn--sm" onclick={() => jump(s)}>Jump to session</button>
                <button class="bd-btn bd-btn--ghost bd-btn--sm" onclick={() => app.showSession(s)}>Show on map</button>
                {#if s.state === 'ready'}
                  <button class="bd-btn bd-btn--ghost bd-btn--sm" onclick={() => seen(s)}>Mark as seen</button>
                {/if}
              </div>
              {#if notes[s.id]}
                <p class="note" role="status">{notes[s.id]}</p>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
      <p class="rule">You answer in the agent’s own window. Braid never answers for you.</p>
    </div>
  {:else if app.agentsTab === 'worktrees'}
    <WorktreesTab />
  {:else}
    <div id="agents-panel-fleet" role="tabpanel" aria-labelledby="agents-tab-fleet" class="body">
      {#if fleet.length === 0}
        <p class="empty">
          No agents yet. Start Claude Code or Codex in one of this workspace’s repos and Braid will notice. If
          nothing shows, run <code>braid install</code> once.
        </p>
      {:else}
        <ul class="list cards">
          {#each fleet as s (s.id)}
            <li>
              <!-- The title button is the keyboard way in; a click anywhere on the card does the same. -->
              <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
              <article class="bd-session card" class:picked={app.session === s.id} onclick={() => app.showSession(s)}>
                <header>
                  <span class={markerClass(s)} aria-hidden="true">{s.monogram}</span>
                  <h4>
                    <button class="name" onclick={(e) => { e.stopPropagation(); app.showSession(s); }}>{title(s)}</button>
                  </h4>
                  <span class={badge(s)} title={s.guessed ? 'No activity for 30 minutes; probably closed' : undefined}
                    >{stateLabel(s)}</span
                  >
                </header>
                {#if s.state === 'waiting' && s.summary}
                  <p class="wants">{s.summary}</p>
                {/if}
                <span class="bd-where">{context(s)}</span>
                {#if s.files.length}
                  <span class="bd-files">
                    {s.files.slice(0, 3).join(', ')}{s.edited > 3 ? ` +${s.edited - 3} more` : ''}
                  </span>
                {/if}
                <footer>
                  <span class="bd-add">+{formatNumber(s.added)}</span>
                  <span class="bd-del">−{formatNumber(s.removed)}</span>
                  <span>{duration((s.state === 'ended' ? s.last : now) - s.started)}</span>
                </footer>
              </article>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
</aside>

<style>
  .agents {
    position: absolute;
    top: calc(var(--space-2) + var(--map-top, 0px));
    left: var(--space-2);
    z-index: 4;
    width: min(var(--panel-width), calc(100% - 2 * var(--space-2)));
    max-height: calc(100% - var(--space-2) - var(--space-3) - 64px - var(--map-top, 0px));
    display: flex;
    flex-direction: column;
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    background: var(--surface-raised);
    box-shadow: var(--shadow-raised);
    font: var(--body-sm);
    color: var(--ink);
    animation: slide 160ms cubic-bezier(0.2, 0.8, 0.2, 1);
  }
  @keyframes slide {
    from {
      transform: translateX(calc(-1 * var(--space-2)));
      opacity: 0;
    }
  }
  .agents > header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-2) var(--space-2) var(--space-3);
    border-bottom: 1px solid var(--line);
  }
  .tabs {
    display: inline-flex;
    padding: 2px;
    border-radius: var(--radius-pill);
    background: var(--surface-sunken);
    border: 1px solid var(--line);
  }
  .tab {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    padding: 4px var(--space-3);
    border: 0;
    border-radius: var(--radius-pill);
    background: transparent;
    color: var(--ink-muted);
    font: var(--label);
    letter-spacing: var(--label-tracking);
    cursor: pointer;
  }
  .tab[aria-selected='true'] {
    background: var(--surface-raised);
    color: var(--ink);
    box-shadow: inset 0 0 0 1px var(--line-strong);
  }
  .tab:focus-visible,
  .name:focus-visible,
  .bd-btn:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
  .count {
    font: var(--code-sm);
    font-variant-numeric: tabular-nums;
  }
  .close {
    width: 26px;
    padding: 0;
    justify-content: center;
    color: var(--ink-muted);
  }
  .body {
    overflow-y: auto;
    scrollbar-color: var(--line-strong) transparent;
    scrollbar-width: thin;
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .item {
    width: auto;
  }
  .item.picked {
    box-shadow: inset var(--stroke-strong) 0 0 var(--accent);
  }
  .item .bd-ctx {
    overflow-wrap: anywhere;
  }
  .item .bd-actions {
    flex-wrap: wrap;
  }
  .note {
    grid-column: 2;
    margin: 0;
    color: var(--ink-muted);
    overflow-wrap: anywhere;
  }
  .cards {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3);
  }
  .card {
    width: auto;
    cursor: pointer;
  }
  .card:hover {
    border-color: var(--line-strong);
  }
  .card.picked {
    border-color: var(--accent);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .name {
    padding: 0;
    border: 0;
    background: none;
    color: var(--ink);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .wants {
    margin: 0;
    font-weight: 600;
  }
  .bd-where,
  .bd-files {
    overflow-wrap: anywhere;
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
  .empty + .rule {
    border-top: 0;
    padding-top: 0;
  }
  code {
    font: var(--code-sm);
    color: var(--ink);
  }
</style>
