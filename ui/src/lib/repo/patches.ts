// Patches: what the diff in front of you shows, copied or saved, and a
// patch from a file or the clipboard, checked before anything changes.

import { failure } from './api.ts';
import type { MenuItem } from './store.svelte.ts';
import { loadPref, repo, savePref } from './store.svelte.ts';
import { plural, short } from './text.ts';
import type { PatchCheck, PatchOf, PatchText } from './types.ts';

const FOLDER_KEY = 'braid.patch-folder';

/** A file name out of a branch, a path or a subject. */
export function patchName(text: string): string {
  const slug = text
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/[^\w.]+/g, '-')
    .replace(/-+\./g, '.')
    .replace(/^[-.]+|[-.]+$/g, '')
    .slice(0, 60)
    .replace(/-+$/, '');
  return `${slug || 'changes'}.patch`;
}

/** The change a commit makes, named after it. */
export const commitPatch = (sha: string, subject: string): [PatchOf, string[], string] => [
  { from: 'commit', sha, parent: 1 },
  [],
  patchName(`${short(sha)}-${subject}`),
];

/** Copy and Save for one change, for menus. `paths` empty: all of it. */
export function patchItems(of: PatchOf, paths: string[], name: string): MenuItem[] {
  return [
    { label: 'Copy as patch', run: () => void copyPatch(of, paths) },
    { label: 'Save as patch…', run: () => savePatch(of, paths, name) },
  ];
}

export async function copyPatch(of: PatchOf, paths: string[] = []): Promise<void> {
  const api = repo.api;
  if (!api) return;
  let text: string;
  try {
    text = await api.patch(of, paths);
  } catch (e) {
    repo.problem = failure(e);
    return;
  }
  try {
    await navigator.clipboard.writeText(text);
    repo.say('Copied the patch.');
  } catch {
    repo.say('The browser didn’t allow copying here. Save the patch instead.');
  }
}

export function savePatch(of: PatchOf, paths: string[], name: string): void {
  const api = repo.api;
  if (!api) return;
  const folder = loadPref(FOLDER_KEY) || '~/Downloads';
  repo.ask({
    title: 'Save as patch',
    fields: [
      {
        kind: 'text',
        id: 'to',
        label: 'Save to',
        value: `${folder}/${name}`,
        mono: true,
        help: 'A new file on this machine; ~ is your home folder.',
        validate: (v) =>
          !/^(~\/|\/)/.test(v.trim())
            ? 'Start with / or ~ for your home folder.'
            : /[^/]\.(patch|diff)$/.test(v.trim())
              ? null
              : 'End the name in .patch or .diff.',
      },
    ],
    submit: () => 'Save patch',
    run: async (v) => {
      const to = String(v.to ?? '').trim();
      try {
        const r = await api.savePatch(of, paths, to);
        savePref(FOLDER_KEY, to.slice(0, to.lastIndexOf('/')) || '/');
        repo.say(`Saved ${r.file}.`);
      } catch (e) {
        repo.problem = failure(e);
      }
    },
  });
}

/** Everything not committed: staged, unstaged and new files. */
export const LOCAL: PatchOf = { from: 'tree', base: 'HEAD' };

export const localName = (): string => patchName(`${repo.state?.head.branch ?? 'local'}-changes`);

/** Bytes as braidd takes them: text when they are UTF-8, else base64, so
 * that a patch for a file in another encoding isn't rewritten. */
export function patchText(bytes: Uint8Array): PatchText {
  try {
    return { patch: new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes) };
  } catch {
    let s = '';
    for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
    return { base64: btoa(s) };
  }
}

/** Asks for a patch file, then offers to apply it. */
export function applyPatchFile(): void {
  const input = document.createElement('input');
  input.type = 'file';
  input.accept = '.patch,.diff,.txt,.eml,.mbox';
  input.onchange = () => {
    const f = input.files?.[0];
    if (f) void f.arrayBuffer().then((b) => offerPatch(patchText(new Uint8Array(b)), f.name));
  };
  input.click();
}

/** Offers to apply the patch on the clipboard; where the browser won't
 * read it, asks for it to be pasted. */
export async function applyPatchClipboard(): Promise<void> {
  let text: string | null = null;
  try {
    text = await navigator.clipboard.readText();
  } catch {
    // Not allowed, or no such API here.
  }
  if (text !== null) return offerPatch({ patch: text }, 'the clipboard');
  repo.ask({
    title: 'Apply a patch',
    fields: [{ kind: 'textarea', id: 'patch', label: 'Paste the patch here', value: '', rows: 12, mono: true }],
    submit: () => 'Check it',
    run: async (v) => {
      // The next dialog opens once this one has closed.
      setTimeout(() => void offerPatch({ patch: `${String(v.patch ?? '').trimEnd()}\n` }, 'what you pasted'), 0);
    },
  });
}

/** Checks a patch and, when it fits, shows what it changes and asks. */
export async function offerPatch(text: PatchText, from: string): Promise<void> {
  const api = repo.api;
  if (!api) return;
  let check: PatchCheck;
  try {
    check = await api.checkPatch(text);
  } catch (e) {
    repo.problem = failure(e);
    return;
  }
  if (check.problem !== null) {
    repo.problem = {
      message: check.here
        ? `Your files have the changes from ${from} already.`
        : `The patch from ${from} doesn’t fit the files here, so nothing changed.`,
      output: check.problem,
    };
    return;
  }
  const count = (n: number | null, sign: string): string => (n === null ? '' : `${sign}${n}`);
  const list = check.files.map((f) => `${f.path}  ${f.added === null ? 'binary' : `${count(f.added, '+')} ${count(f.removed, '−')}`}`);
  const files = plural(check.files.length, 'file');
  repo.ask({
    title: `Apply the patch from ${from}`,
    fields: [
      { kind: 'note', id: 'fits', tone: 'ok', text: `It fits. It changes ${files} on disk, unstaged, and Braid can undo it.` },
      { kind: 'code', id: 'files', label: 'Changes', text: list.join('\n') },
    ],
    submit: () => `Apply to ${files}`,
    run: async () => {
      const r = await repo.write('Apply a patch', 'patch/apply', text, `Applied the patch to ${files}.`);
      if (r?.ok) repo.mode = 'changes';
    },
  });
}
