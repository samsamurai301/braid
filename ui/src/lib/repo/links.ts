// Issue references in commit messages as links: `#123` to the forge's
// issue, or whatever patterns the repo names (braidd's GET forge `links`).

import type { IssueLink } from './types.ts';

export interface LinkPiece {
  text: string;
  /** Where it points, for a reference; null for plain text. */
  url: string | null;
}

interface Compiled {
  re: RegExp;
  url: string;
}

const compiled = new Map<string, Compiled | null>();

function compile(l: IssueLink): Compiled | null {
  const key = `${l.pattern}\u0001${l.url}`;
  if (compiled.has(key)) return compiled.get(key) ?? null;
  let c: Compiled | null = null;
  try {
    c = { re: new RegExp(l.pattern, 'g'), url: l.url };
  } catch {
    c = null;
  }
  compiled.set(key, c);
  return c;
}

/** Only http and https links, so a pattern can't make a `javascript:` URL. */
function safeUrl(u: string): string | null {
  try {
    const parsed = new URL(u);
    return parsed.protocol === 'https:' || parsed.protocol === 'http:' ? parsed.toString() : null;
  } catch {
    return null;
  }
}

/** Splits text into plain runs and links; the earliest match wins where
 * patterns overlap. */
export function linkify(text: string, links: IssueLink[]): LinkPiece[] {
  const found: { start: number; end: number; url: string }[] = [];
  for (const l of links) {
    const c = compile(l);
    if (!c) continue;
    c.re.lastIndex = 0;
    let m: RegExpExecArray | null;
    while ((m = c.re.exec(text))) {
      if (!m[0]) {
        c.re.lastIndex++;
        continue;
      }
      const url = safeUrl(c.url.replace(/\$(\d)/g, (_, d: string) => encodeURIComponent(m?.[Number(d)] ?? '')));
      if (url) found.push({ start: m.index, end: m.index + m[0].length, url });
    }
  }
  found.sort((a, b) => a.start - b.start || b.end - a.end);
  const out: LinkPiece[] = [];
  let at = 0;
  for (const f of found) {
    if (f.start < at) continue;
    if (f.start > at) out.push({ text: text.slice(at, f.start), url: null });
    out.push({ text: text.slice(f.start, f.end), url: f.url });
    at = f.end;
  }
  if (at < text.length) out.push({ text: text.slice(at), url: null });
  return out;
}
