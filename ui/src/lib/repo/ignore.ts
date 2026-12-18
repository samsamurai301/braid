// Ignore-file templates (Fork: .gitignore template picker): finding one by
// name, and which of its lines a file doesn't have yet.

import type { IgnoreTemplate } from './types.ts';

/** Templates whose name or id contains the text, best matches first. */
export function filterTemplates(list: IgnoreTemplate[], text: string): IgnoreTemplate[] {
  const q = text.trim().toLowerCase();
  if (!q) return list;
  const hit = list.filter((t) => t.name.toLowerCase().includes(q) || t.id.toLowerCase().includes(q));
  const starts = (t: IgnoreTemplate) => (t.name.toLowerCase().startsWith(q) ? 0 : 1);
  return hit.sort((a, b) => starts(a) - starts(b) || a.name.localeCompare(b.name));
}

/** The template named exactly (any case), or null. */
export function findTemplate(list: IgnoreTemplate[], name: string): IgnoreTemplate | null {
  const q = name.trim().toLowerCase();
  return list.find((t) => t.name.toLowerCase() === q || t.id.toLowerCase() === q) ?? null;
}

/** The template's patterns the file doesn't have yet, in order. Comments
 * and blank lines aren't patterns and never count. */
export function newLines(template: string[], existing: string): string[] {
  const have = new Set(
    existing
      .split('\n')
      .map((l) => l.trim())
      .filter((l) => l && !l.startsWith('#')),
  );
  const out: string[] = [];
  for (const raw of template) {
    const l = raw.trim();
    if (!l || l.startsWith('#') || have.has(l) || out.includes(l)) continue;
    out.push(l);
  }
  return out;
}
