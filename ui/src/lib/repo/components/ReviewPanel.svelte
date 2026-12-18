<script lang="ts">
  // An agent's review of a branch: the person's own Claude Code or Codex,
  // run on this machine with their account, tools off. Shown as text; it
  // changes nothing.
  import { cancelSince } from '../extras.ts';
  import { repo } from '../store.svelte.ts';
  import SidePanel from './SidePanel.svelte';

  let { title, text, error, started }: { title: string; text: string | null; error: string | null; started: number } = $props();
</script>

<SidePanel {title}>
  <div class="review">
    {#if error}
      <p class="msg" role="alert">{error}</p>
    {:else if text === null}
      <p class="msg" role="status">The agent is reading the changes. This runs on your machine with your own account and can take a minute.</p>
      <button class="bd-btn bd-btn--sm" onclick={() => void cancelSince(started).then(() => (repo.panel = null))}>Cancel</button>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre class="text" tabindex="0" aria-label="The review">{text}</pre>
      <p class="note">Written by an agent: check it against the code before acting on it.</p>
    {/if}
  </div>
</SidePanel>

<style>
  .review {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    justify-items: start;
  }
  .msg,
  .note {
    margin: 0;
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .text {
    margin: 0;
    width: 100%;
    font: var(--body-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--ink);
  }
</style>
