<script lang="ts">
  // Who wrote the lines a commit adds: a sentence and a ribbon, from the
  // note sealed with it. Lines without evidence stay unknown.
  import { AUTHORSHIP } from '../../map/lens.ts';
  import { gradeWords, plural, shareWords } from '../text.ts';
  import type { CommitAuthorship } from '../types.ts';

  let { of, merge = false }: { of: CommitAuthorship; merge?: boolean } = $props();

  const parts = $derived(AUTHORSHIP.map((a) => ({ ...a, lines: of[a.kind] })).filter((a) => a.lines > 0));
</script>

<div class="authorship">
  <div class="bd-ribbon" role="img" aria-label={parts.map((p) => `${p.label}: ${plural(p.lines, 'line')}`).join('; ')}>
    {#each parts as p (p.kind)}
      <i class="bd-auth bd-auth--{p.kind}" style:flex={p.lines} title="{p.title}: {plural(p.lines, 'line')}"></i>
    {/each}
  </div>
  <p>
    {shareWords(of, merge)}
    {#if of.grade}
      <span class="bd-grade bd-grade--{of.grade.toLowerCase()}" title={gradeWords(of.grade)}>{of.grade}</span>
      <span class="hidden">{gradeWords(of.grade)}</span>
    {/if}
  </p>
</div>

<style>
  .authorship {
    display: grid;
    gap: var(--space-1);
    max-width: 520px;
    padding-top: var(--space-1);
  }
  p {
    margin: 0;
    font: var(--body-sm);
  }
  .bd-grade {
    vertical-align: middle;
  }
  .hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
