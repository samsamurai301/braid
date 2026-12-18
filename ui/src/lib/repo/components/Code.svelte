<script lang="ts">
  // A block of code, syntax-highlighted by the file's language, for a
  // `<pre>` (conflict sides, the result).
  import { langFor, tokenizeBlock } from '../syntax.ts';

  let { text, path }: { text: string; path: string } = $props();
  const toks = $derived(tokenizeBlock(langFor(path), text));
</script>

{#each toks as t, i (i)}{#if t.kind}<span class="tk-{t.kind}">{t.text}</span>{:else}{t.text}{/if}{/each}
