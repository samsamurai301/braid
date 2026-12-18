<script lang="ts">
  // Text with issue references as links (`#123` to the forge's issue, or
  // the repo's own patterns), opening in a new tab.
  import { linkify } from '../links.ts';
  import { repo } from '../store.svelte.ts';

  let { text }: { text: string } = $props();
  const pieces = $derived(repo.forge?.links.length ? linkify(text, repo.forge.links) : [{ text, url: null }]);
</script>

{#each pieces as p, i (i)}{#if p.url}<a class="issue" href={p.url} target="_blank" rel="noopener noreferrer" onclick={(e) => e.stopPropagation()}>{p.text}</a>{:else}{p.text}{/if}{/each}

<style>
  .issue {
    color: inherit;
    text-decoration: underline;
    text-decoration-color: var(--line-strong);
    text-underline-offset: 2px;
  }
  .issue:hover {
    text-decoration-color: currentColor;
  }
</style>
