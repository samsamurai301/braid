<script lang="ts">
  // The context menu: arrow keys move, Enter runs, Escape or a click
  // outside closes, and focus goes back to where it came from.
  import { tick } from 'svelte';
  import { repo, type MenuItem } from '../store.svelte.ts';

  let el = $state<HTMLElement>();
  let from: HTMLElement | null = null;

  const m = $derived(repo.menu);

  const enabled = (it: MenuItem): it is Extract<MenuItem, { label: string }> => 'label' in it && !it.disabled;

  $effect(() => {
    if (!m) return;
    // Where focus goes back to when it closes.
    const active = document.activeElement;
    if (active instanceof HTMLElement && !el?.contains(active)) from = active;
    void tick().then(() => {
      if (!el) return;
      // Keep it on screen.
      const r = el.getBoundingClientRect();
      const x = Math.max(4, Math.min(m.x, innerWidth - r.width - 8));
      const y = m.y + r.height > innerHeight - 8 ? Math.max(4, m.y - r.height - 4) : m.y;
      el.style.left = `${x}px`;
      el.style.top = `${y}px`;
      el.querySelector<HTMLElement>('[role="menuitem"]:not([aria-disabled="true"])')?.focus();
    });
  });

  function close(): void {
    repo.menu = null;
    queueMicrotask(() => {
      if (from?.isConnected) from.focus();
    });
  }

  function run(it: MenuItem): void {
    if (!enabled(it)) return;
    repo.menu = null;
    it.run();
  }

  function onKey(e: KeyboardEvent): void {
    const items = [...(el?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([aria-disabled="true"])') ?? [])];
    const i = items.indexOf(document.activeElement as HTMLElement);
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      items[(i + 1) % items.length]?.focus();
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      items[(i - 1 + items.length) % items.length]?.focus();
    } else if (e.key === 'Home') {
      e.preventDefault();
      items[0]?.focus();
    } else if (e.key === 'End') {
      e.preventDefault();
      items[items.length - 1]?.focus();
    } else if (e.key === 'Escape' || e.key === 'Tab') {
      e.preventDefault();
      e.stopPropagation();
      close();
    }
  }
</script>

<svelte:window
  onpointerdown={(e) => {
    if (m && el && !el.contains(e.target as Node)) repo.menu = null;
  }}
/>

{#if m}
  <div
    class="menu"
    role="menu"
    aria-label={m.label}
    tabindex="-1"
    style:left="{m.x}px"
    style:top="{m.y}px"
    bind:this={el}
    onkeydown={onKey}
  >
    {#each m.items as it, i (i)}
      {#if 'separator' in it}
        <div class="sep" role="separator"></div>
      {:else}
        <button
          role="menuitem"
          class:danger={it.danger}
          aria-disabled={it.disabled ? 'true' : undefined}
          tabindex="-1"
          onclick={() => run(it)}
        >
          <span>{it.label}</span>
          {#if it.hint}<kbd class="bd-kbd">{it.hint}</kbd>{/if}
        </button>
      {/if}
    {/each}
  </div>
{/if}

<style>
  .menu {
    position: fixed;
    z-index: 40;
    min-width: 220px;
    max-width: 360px;
    padding: var(--space-1);
    background: var(--surface-raised);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-pop);
    display: grid;
  }
  button {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    min-height: 30px;
    padding: 0 var(--space-3);
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    font: var(--body-sm);
    color: var(--ink);
    text-align: left;
    cursor: pointer;
  }
  button span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  button:hover,
  button:focus-visible {
    background: var(--accent-soft);
    outline: none;
  }
  button:focus-visible {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  button.danger {
    color: var(--crit);
  }
  button[aria-disabled='true'] {
    color: var(--ink-faint);
    cursor: default;
    background: transparent;
  }
  .sep {
    height: 1px;
    margin: var(--space-1) var(--space-2);
    background: var(--line);
  }
</style>
