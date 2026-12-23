<script lang="ts">
  // A submodule in a diff: the commits its move brings in and leaves
  // behind, rather than two SHAs.
  import { ago } from '../../format.ts';
  import { dateTime, plural, short, submoduleWords } from '../text.ts';
  import type { SubmoduleMove } from '../types.ts';

  let { of, path }: { of: SubmoduleMove; path: string } = $props();

  const lists = $derived([
    { name: 'Brings in', commits: of.added },
    { name: 'Leaves behind', commits: of.removed },
  ].filter((l) => l.commits.length));
</script>

<div class="sub">
  <p>
    {submoduleWords(of)}
    {#if of.dirty}It also has changes of its own that aren’t committed.{/if}
  </p>
  {#if of.old && of.new && of.old !== of.new}
    <p class="shas"><code title={of.old}>{short(of.old)}</code> → <code title={of.new}>{short(of.new)}</code></p>
  {/if}
  {#each lists as l (l.name)}
    <section aria-label="{l.name}: {path}">
      <h3>{l.name} {plural(l.commits.length, 'commit')}</h3>
      <ul>
        {#each l.commits as c (c.sha)}
          <li>
            <code title={c.sha}>{short(c.sha)}</code>
            <span class="subject">{c.subject}</span>
            <span class="who">{c.author} · <span title={dateTime(c.time)}>{ago(c.time)}</span></span>
          </li>
        {/each}
      </ul>
    </section>
  {/each}
  {#if of.more}<p class="faint">There are more: only the newest 100 each way are listed.</p>{/if}
</div>

<style>
  .sub {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-4);
    font: var(--body-sm);
  }
  p,
  h3,
  ul {
    margin: 0;
  }
  h3 {
    font: var(--label);
    color: var(--ink-muted);
    margin-bottom: var(--space-1);
  }
  ul {
    padding: 0;
    list-style: none;
  }
  li {
    display: grid;
    grid-template-columns: 72px minmax(0, 1fr) auto;
    gap: var(--space-3);
    align-items: baseline;
    padding: var(--space-1) 0;
    border-bottom: 1px solid var(--line);
  }
  code {
    font: var(--code-sm);
    color: var(--ink-muted);
  }
  .subject {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .who,
  .faint {
    color: var(--ink-muted);
  }
</style>
