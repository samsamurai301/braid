import { afterEach, describe, expect, it, vi } from 'vitest';
import { render } from 'svelte/server';
import type { RepoApi } from '../src/lib/repo/api.ts';
import { actionList } from '../src/lib/repo/actions.ts';
import RangeView from '../src/lib/repo/components/RangeView.svelte';
import { invalid } from '../src/lib/repo/dialogs.ts';
import { changeMenu, commitMenu, fileMenu, stashMenu, toolbarMore } from '../src/lib/repo/menus.ts';
import { commitPatch, offerPatch, patchName, patchText, savePatch } from '../src/lib/repo/patches.ts';
import { repo, type MenuItem } from '../src/lib/repo/store.svelte.ts';
import type { PatchCheck, PatchOf } from '../src/lib/repo/types.ts';

const labels = (items: MenuItem[]): string[] => items.flatMap((i) => ('label' in i ? [i.label] : []));
const pick = (items: MenuItem[], label: string): void => {
  const i = items.find((x) => 'label' in x && x.label === label);
  if (i && 'run' in i) i.run();
  else throw new Error(`no ${label}`);
};
const settle = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

describe('patches', () => {
  const asked: [PatchOf, string[]][] = [];
  const posted: [string, object][] = [];
  let check: PatchCheck = { files: [], problem: null, here: false };
  const use = (): void => {
    vi.spyOn(repo, 'refresh').mockResolvedValue(undefined);
    repo.api = {
      patch: (of: PatchOf, paths: string[] = []) => (asked.push([of, paths]), Promise.resolve('diff')),
      savePatch: (of: PatchOf, paths: string[], to: string) => (posted.push(['save', { of, paths, to }]), Promise.resolve({ ok: true, file: to, bytes: 1 })),
      checkPatch: () => Promise.resolve(check),
      post: (path: string, body: object) => (posted.push([path, body]), Promise.resolve({ ok: true, conflicts: [] })),
    } as unknown as RepoApi;
  };

  afterEach(() => {
    repo.api = null;
    repo.dialog = null;
    repo.problem = null;
    repo.mode = 'history';
    asked.length = posted.length = 0;
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it('are offered for a commit, a file of any diff, a stash and local changes', async () => {
    use();
    vi.stubGlobal('navigator', { platform: 'MacIntel', clipboard: { writeText: () => Promise.resolve() } });
    const c = { sha: 'abcdef1234567890', parents: [], author: '', email: '', time: 0, subject: 'Fix: the Café’s total', refs: [], ai: false };
    pick(commitMenu(c), 'Copy as patch');
    pick(fileMenu('src/new.ts', 'abc', { from: 'range', base: 'a', sha: 'b' }, 'src/old.ts'), 'Copy as patch');
    pick(changeMenu('src/a.ts', 'index', false), 'Copy as patch');
    pick(stashMenu({ index: 2, sha: 's', message: 'wip', time: 0 }), 'Copy as patch');
    pick(toolbarMore(), 'Copy local changes as a patch');
    await settle();
    expect(asked).toEqual([
      [{ from: 'commit', sha: c.sha, parent: 1 }, []],
      [{ from: 'range', base: 'a', sha: 'b' }, ['src/old.ts', 'src/new.ts']],
      [{ from: 'index' }, ['src/a.ts']],
      [{ from: 'stash', index: 2 }, []],
      [{ from: 'tree', base: 'HEAD' }, []],
    ]);
    expect(labels(toolbarMore())).toEqual(expect.arrayContaining(['Apply a patch file…', 'Apply the patch on the clipboard…']));
    expect(actionList().map((a) => a.id)).toEqual(expect.arrayContaining(['g:patch-copy', 'g:patch-save', 'g:patch-apply', 'g:patch-paste']));
    expect(render(RangeView, { props: { base: 'a', sha: 'b' } }).body).not.toContain('Patch of these changes');
    expect(commitPatch(c.sha, c.subject)[2]).toBe('abcdef1-Fix-the-Cafe-s-total.patch');
  });

  it('save to a new file with a name that fits', async () => {
    use();
    savePatch({ from: 'work' }, ['a.ts'], patchName('../a b?.ts'));
    const d = repo.dialog;
    if (!d) throw new Error('no dialog');
    const to = d.fields[0];
    expect(to?.kind === 'text' && to.value).toBe('~/Downloads/a-b.ts.patch');
    expect(invalid(d.fields, { to: 'x.patch' })).toBe('Start with / or ~ for your home folder.');
    expect(invalid(d.fields, { to: '~/x' })).toBe('End the name in .patch or .diff.');
    expect(invalid(d.fields, { to: '~/x.diff' })).toBeNull();
    await d.run({ to: ' ~/x.diff ' });
    expect(posted).toEqual([['save', { of: { from: 'work' }, paths: ['a.ts'], to: '~/x.diff' }]]);
  });

  it('from elsewhere are checked, shown, and applied only when they fit', async () => {
    use();
    check = { files: [{ path: 'a.ts', added: 1, removed: 2 }, { path: 'b.png', added: null, removed: null }], problem: null, here: false };
    await offerPatch({ patch: 'diff' }, 'x.patch');
    expect(posted).toEqual([]);
    const code = repo.dialog?.fields.find((f) => f.kind === 'code');
    expect(code?.kind === 'code' && code.text).toBe('a.ts  +1 −2\nb.png  binary');
    expect(repo.dialog?.submit({})).toBe('Apply to 2 files');
    await repo.dialog?.run({});
    expect([posted, repo.mode]).toEqual([[['patch/apply', { patch: 'diff' }]], 'changes']);

    repo.dialog = null;
    check = { files: [], problem: 'error: a.ts: patch does not apply', here: false };
    await offerPatch({ patch: 'diff' }, 'x.patch');
    expect([repo.dialog, repo.problem]).toEqual([null, { message: 'The patch from x.patch doesn’t fit the files here, so nothing changed.', output: check.problem }]);
    check = { ...check, here: true };
    await offerPatch({ patch: 'diff' }, 'the clipboard');
    expect(repo.problem?.message).toBe('Your files have the changes from the clipboard already.');
  });

  it('keep their bytes when they aren’t UTF-8', () => {
    expect(patchText(new TextEncoder().encode('é\r\n'))).toEqual({ patch: 'é\r\n' });
    expect(patchText(new Uint8Array([0x63, 0xe9, 0x0a]))).toEqual({ base64: 'Y+kK' });
  });
});
