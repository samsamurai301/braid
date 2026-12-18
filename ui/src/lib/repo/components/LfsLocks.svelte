<script lang="ts">
  // Git LFS locks: asked from the LFS server only when this opens (a
  // network call), with lock and unlock. Forcing someone else's unlock asks
  // first.
  import { failure } from '../api.ts';
  import { lfsLock, lfsUnlock } from '../extras.ts';
  import { repo } from '../store.svelte.ts';
  import { plural } from '../text.ts';
  import type { LfsLock } from '../types.ts';
  import SidePanel from './SidePanel.svelte';

  let locks = $state.raw<LfsLock[] | null>(null);
  let error = $state<string | null>(null);
  let path = $state('');

  $effect(() => {
    const api = repo.api;
    void repo.version;
    if (!api) return;
    let gone = false;
    error = null;
    api
      .lfsLocks()
      .then((r) => {
        if (!gone) locks = r.locks;
      })
      .catch((e: unknown) => {
        if (!gone) error = failure(e).message;
      });
    return () => {
      gone = true;
    };
  });
</script>

<SidePanel title="Git LFS locks">
  <div class="locks">
    <form
      class="lock"
      onsubmit={(e) => {
        e.preventDefault();
        if (path.trim()) lfsLock(path.trim());
        path = '';
      }}
    >
      <label>
        <span class="lab">Lock a file</span>
        <input type="text" bind:value={path} placeholder="assets/hero.psd" autocomplete="off" spellcheck="false" />
      </label>
      <button class="bd-btn bd-btn--sm" type="submit" aria-disabled={path.trim() ? undefined : 'true'}>Lock</button>
    </form>
    {#if error}
      <p class="msg" role="alert">{error}</p>
    {:else if !locks}
      <p class="msg" role="status">Asking the LFS server…</p>
    {:else if !locks.length}
      <p class="msg">No files are locked.</p>
    {:else}
      <p class="msg">{plural(locks.length, 'locked file')}</p>
      <ul>
        {#each locks as l (l.id)}
          <li>
            <span class="path">{l.path}</span>
            <span class="who">{l.owner}{l.locked_at ? `, ${new Date(l.locked_at).toLocaleString('en')}` : ''}</span>
            <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => lfsUnlock(l.path)}>Unlock</button>
            <button class="bd-btn bd-btn--sm bd-btn--ghost" onclick={() => lfsUnlock(l.path, l.owner)}>Force unlock</button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</SidePanel>

<style>
  .locks {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
  }
  .lock {
    display: flex;
    align-items: flex-end;
    gap: var(--space-2);
  }
  label {
    flex: 1;
    display: grid;
    gap: var(--space-1);
  }
  .lab {
    font: var(--label);
    color: var(--ink-muted);
  }
  input {
    font: var(--code-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    padding: var(--space-1) var(--space-2);
    min-height: 28px;
  }
  .msg {
    margin: 0;
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) 0;
    border-bottom: 1px solid var(--line);
    font: var(--body-sm);
  }
  .path {
    font: var(--code-sm);
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .who {
    color: var(--ink-muted);
  }
</style>
