<script lang="ts">
  // Every git dialog: fields from a spec, the primary button named by its
  // verb with numbers, Escape to close, focus trapped by the native dialog.
  import Check from '@lucide/svelte/icons/check';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import { tick } from 'svelte';
  import { initialValues, invalid, type DialogSpec, type Field, type Tried, type Values } from '../dialogs.ts';
  import { repo } from '../store.svelte.ts';
  import ChooseField from './ChooseField.svelte';

  let { spec }: { spec: DialogSpec } = $props();

  let dialog = $state<HTMLDialogElement>();
  let values = $state<Values>({});
  let running = $state(false);
  /** Running long enough to offer leaving it in the background. */
  let slow = $state(false);
  let stopping = $state(false);
  /** It didn't work, and the dialog stayed open to try again. */
  let failed = $state(false);
  let tried = $state(false);
  /** The test that's running, and how the last one went, for the values it
   * was given: others say nothing yet. */
  let testing = $state(false);
  let tested = $state<(Tried & { of: string }) | null>(null);
  let from: HTMLElement | null = null;

  $effect(() => {
    // A new spec: fresh values, opened as a modal.
    values = initialValues(spec.fields);
    tried = false;
    running = false;
    slow = false;
    stopping = false;
    failed = false;
    testing = false;
    tested = null;
    from = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    void tick().then(() => {
      if (dialog && !dialog.open) dialog.showModal();
      const first = dialog?.querySelector<HTMLElement>('input:not([type="checkbox"]), textarea, select, input');
      if (first) first.focus();
      else dialog?.querySelector<HTMLElement>('.go')?.focus();
    });
  });

  const why = $derived(invalid(spec.fields, values));
  const label = $derived(spec.submit(values));
  const answer = $derived(tested?.of === JSON.stringify(values) ? tested : null);

  function close(): void {
    if (dialog?.open) dialog.close();
    if (repo.dialog === spec) repo.dialog = null;
    queueMicrotask(() => {
      if (from?.isConnected) from.focus();
    });
  }

  /** Cancel, or Escape: closes the dialog, or stops git first when it's
   * running; the dialog goes once git has ended. */
  function cancel(): void {
    if (!running) {
      if (testing) void repo.cancel();
      close();
      return;
    }
    if (stopping) return;
    stopping = true;
    void repo.cancel();
  }

  async function test(f: Field & { kind: 'test' }): Promise<void> {
    if (testing || running) return;
    const mine = spec;
    const of = JSON.stringify(values);
    testing = true;
    tested = null;
    const how = await f.run($state.snapshot(values));
    if (spec !== mine) return;
    testing = false;
    tested = { ...how, of };
  }

  async function submit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    tried = true;
    if (why || running) return;
    if (testing) await repo.cancel();
    running = true;
    failed = false;
    const mine = spec;
    const wait = setTimeout(() => (slow = true), 700);
    try {
      const keep = await mine.run(values);
      if (keep === false) {
        failed = true;
        return;
      }
      // The action may have opened another dialog in this one's place.
      if (repo.dialog === mine) close();
    } finally {
      clearTimeout(wait);
      running = false;
      slow = false;
      stopping = false;
    }
  }

  function str(id: string): string {
    const v = values[id];
    return typeof v === 'string' ? v : '';
  }
</script>

<dialog
  bind:this={dialog}
  aria-labelledby="dlg-title"
  onclose={() => {
    if (repo.dialog === spec) repo.dialog = null;
  }}
  oncancel={(e) => {
    e.preventDefault();
    cancel();
  }}
>
  <form onsubmit={submit}>
    <h2 id="dlg-title">{spec.title}</h2>
    {#each spec.fields as f (f.id)}
      {#if f.kind === 'note'}
        {@const text = typeof f.text === 'function' ? f.text(values) : f.text}
        {@const tone = typeof f.tone === 'function' ? f.tone(values) : f.tone}
        {#if text}
          <p class="note" class:warn={tone === 'warn'} class:crit={tone === 'crit'} role={tone === 'warn' || tone === 'crit' ? 'alert' : undefined}>
            {#if tone === 'warn' || tone === 'crit'}<TriangleAlert size={16} strokeWidth={1.5} aria-hidden="true" />{:else if tone === 'ok'}<Check
                size={16}
                strokeWidth={1.5}
                aria-hidden="true"
              />{/if}
            <span>{text}</span>
          </p>
        {/if}
      {:else if f.kind === 'code'}
        {@const text = typeof f.text === 'function' ? f.text(values) : f.text}
        {#if text}
          <div class="field">
            <span class="lab" id="code-{f.id}">{f.label}</span>
            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
            <pre class="code" tabindex="0" aria-labelledby="code-{f.id}">{text}</pre>
          </div>
        {/if}
      {:else if f.kind === 'link'}
        <p class="note"><a href={f.url} target="_blank" rel="noopener noreferrer">{f.label}</a></p>
      {:else if f.kind === 'test'}
        <div class="test">
          <button type="button" class="bd-btn bd-btn--sm" aria-disabled={testing || running ? 'true' : undefined} onclick={() => void test(f)}>
            {testing ? 'Testing…' : f.label}
          </button>
          <p class="note" class:crit={answer && !answer.ok} role="status">
            {#if answer}
              {#if answer.ok}<Check size={16} strokeWidth={1.5} aria-hidden="true" />{:else}<TriangleAlert size={16} strokeWidth={1.5} aria-hidden="true" />{/if}
              <span>{answer.text}</span>
            {/if}
          </p>
        </div>
      {:else if f.kind === 'choose'}
        <ChooseField field={f} value={str(f.id)} error={tried && !str(f.id) ? f.missing : null} onpick={(v) => (values[f.id] = v)} />
      {:else if f.kind === 'check'}
        {#if !f.show || f.show(values)}
          <label class="check">
            <input type="checkbox" checked={values[f.id] === true} onchange={(e) => (values[f.id] = e.currentTarget.checked)} />
            <span>{f.label}</span>
          </label>
          {#if f.help}<p class="help">{f.help}</p>{/if}
        {/if}
      {:else if f.kind === 'select'}
        <label class="field">
          <span class="lab">{f.label}</span>
          <select value={str(f.id)} onchange={(e) => (values[f.id] = e.currentTarget.value)}>
            {#each f.options as o (o.value)}
              <option value={o.value}>{o.label}</option>
            {/each}
          </select>
        </label>
        {#if f.help}<p class="help">{f.help}</p>{/if}
      {:else if f.kind === 'textarea'}
        <label class="field">
          <span class="lab">{f.label}</span>
          <textarea
            rows={f.rows ?? 3}
            class:mono={f.mono}
            value={str(f.id)}
            spellcheck="true"
            oninput={(e) => (values[f.id] = e.currentTarget.value)}
          ></textarea>
        </label>
        {#if f.help}<p class="help">{f.help}</p>{/if}
      {:else}
        {@const err = tried && f.validate ? f.validate(str(f.id), values) : null}
        <label class="field">
          <span class="lab">{f.label}</span>
          <input
            type="text"
            class:mono={f.mono}
            value={str(f.id)}
            placeholder={f.placeholder}
            list={f.list?.length ? `dl-${f.id}` : undefined}
            aria-invalid={err ? 'true' : undefined}
            aria-describedby={err ? `err-${f.id}` : f.help ? `help-${f.id}` : undefined}
            autocomplete="off"
            spellcheck="false"
            oninput={(e) => {
              const raw = e.currentTarget.value;
              const v = f.transform ? f.transform(raw) : raw;
              if (v !== raw) e.currentTarget.value = v;
              values[f.id] = v;
            }}
          />
        </label>
        {#if f.picks?.length}
          <div class="picks" role="group" aria-label="{f.label}: suggestions">
            {#each f.picks as p (p.value)}
              <button type="button" class="bd-btn bd-btn--sm" aria-pressed={str(f.id) === p.value} onclick={() => (values[f.id] = p.value)}>{p.label}</button>
            {/each}
          </div>
        {/if}
        {#if f.list?.length}
          <datalist id="dl-{f.id}">
            {#each f.list as o (o)}<option value={o}></option>{/each}
          </datalist>
        {/if}
        {#if err}
          <p class="error" id="err-{f.id}">{err}</p>
        {:else if f.help}
          <p class="help" id="help-{f.id}">{f.help}</p>
        {/if}
      {/if}
    {/each}
    {#if failed && repo.problem}<p class="error" role="alert">{repo.problem.message}</p>{/if}
    <div class="actions">
      {#if running && slow && !stopping}
        <button type="button" class="bd-btn bd-btn--ghost" onclick={close}>Keep running in the background</button>
      {/if}
      <button type="button" class="bd-btn bd-btn--ghost" aria-disabled={stopping ? 'true' : undefined} onclick={cancel}>
        {stopping ? 'Stopping…' : running ? 'Stop' : 'Cancel'}
      </button>
      <button
        type="submit"
        class="go bd-btn"
        class:bd-btn--primary={!spec.danger}
        class:bd-btn--danger={spec.danger}
        aria-disabled={(tried && !!why) || running ? 'true' : undefined}
      >
        {running ? 'Working…' : label}
      </button>
    </div>
  </form>
</dialog>

<style>
  dialog {
    width: min(480px, calc(100vw - 2 * var(--space-4)));
    max-height: calc(100vh - 2 * var(--space-6));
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
  form {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-5);
  }
  h2 {
    margin: 0 0 var(--space-1);
    font: var(--heading);
  }
  .field {
    display: grid;
    gap: var(--space-1);
  }
  .picks {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .picks button {
    max-width: 100%;
    overflow-wrap: anywhere;
  }
  .picks button[aria-pressed='true'] {
    border-color: var(--accent);
    background: var(--surface-sunken);
  }
  .lab {
    font: var(--label);
    color: var(--ink-muted);
  }
  input[type='text'],
  select,
  textarea {
    font: var(--body-sm);
    color: var(--ink);
    background: var(--surface-sunken);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-md);
    padding: var(--space-2) var(--space-3);
    min-height: 34px;
  }
  textarea {
    resize: vertical;
  }
  .mono {
    font: var(--code-sm);
  }
  input[aria-invalid='true'] {
    border-color: var(--crit);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font: var(--body-sm);
    cursor: pointer;
  }
  .check input {
    accent-color: var(--accent);
    width: 16px;
    height: 16px;
    margin: 0;
  }
  .help,
  .note {
    margin: 0;
    font: var(--body-sm);
    color: var(--ink-muted);
  }
  .note {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    color: var(--ink);
  }
  .note :global(svg) {
    flex: none;
    margin-top: 2px;
  }
  .note a {
    color: var(--ink);
    text-decoration: underline;
    text-underline-offset: 2px;
    overflow-wrap: anywhere;
  }
  .test {
    display: grid;
    gap: var(--space-2);
    justify-items: start;
  }
  .test .bd-btn[aria-disabled='true'] {
    opacity: 0.6;
    cursor: default;
  }
  .code {
    margin: 0;
    max-height: 260px;
    overflow: auto;
    font: var(--code-sm);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    background: var(--surface-sunken);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    padding: var(--space-2) var(--space-3);
  }
  .note.warn {
    color: var(--warn);
  }
  .note.crit,
  .error {
    margin: 0;
    font: var(--body-sm);
    color: var(--crit);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
  .go[aria-disabled='true'] {
    opacity: 0.6;
    cursor: default;
  }
</style>
