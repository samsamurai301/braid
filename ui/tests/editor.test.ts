import { afterEach, describe, expect, it } from 'vitest';
import type { RepoApi } from '../src/lib/repo/api.ts';
import { chooseEditor } from '../src/lib/repo/extras.ts';
import { toolbarMore } from '../src/lib/repo/menus.ts';
import { repo } from '../src/lib/repo/store.svelte.ts';
import type { Editors } from '../src/lib/repo/types.ts';

describe('choosing the editor', () => {
  const code = { id: 'code', name: 'VS Code', why: 'core.editor' as const };
  const base: Editors = {
    setting: null, uses: code, automatic: code, problem: null, file: '/h/.braid/settings.toml',
    editors: [{ id: 'code', name: 'VS Code', installed: true }, { id: 'zed', name: 'Zed', installed: true }, { id: 'subl', name: 'Sublime Text', installed: false }],
  };
  let sent: (string | null)[] = [];
  const use = (e: Editors): void => {
    repo.api = {
      editors: () => Promise.resolve(e),
      setEditor: (id: string | null) => (sent.push(id), Promise.resolve({ ...e, setting: id, uses: { id: 'zed', name: 'Zed', why: 'setting' } })),
    } as unknown as RepoApi;
  };
  const options = (): string[] => {
    const f = repo.dialog?.fields.find((x) => x.id === 'editor');
    return f?.kind === 'select' ? f.options.map((o) => o.label) : [];
  };

  afterEach(() => {
    repo.api = null;
    repo.dialog = null;
    sent = [];
  });

  it('says what automatic means and offers what is installed', async () => {
    use(base);
    expect(toolbarMore().some((i) => 'label' in i && i.label === 'Choose the editor…')).toBe(true);
    await chooseEditor();
    expect(options()).toEqual(['Automatic (VS Code, from git’s core.editor)', 'VS Code', 'Zed']);
    await repo.dialog?.run({ editor: 'zed' });
    await repo.dialog?.run({ editor: '' });
    expect(sent).toEqual(['zed', null]);
  });

  it('keeps a command of one’s own, and an editor that has gone', async () => {
    use({ ...base, setting: 'my-ed {file}' });
    await chooseEditor();
    expect(options()[1]).toBe('Your own command: my-ed {file}');
    await repo.dialog?.run({ editor: 'own' });
    expect(sent).toEqual([]);
    use({ ...base, setting: 'subl' });
    await chooseEditor();
    expect(options()).toContain('Sublime Text (not found here)');
  });
});
