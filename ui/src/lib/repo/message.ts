// The commit message being written: what the box starts as, whether it has
// been written in yet, and messages to start from.

import type { MessageHelp } from './types.ts';

/** What is in the commit box. It is kept while the person looks elsewhere:
 * another view, another repo, a reload. */
export interface Draft {
  subject: string;
  body: string;
  amend: boolean;
}

export const NO_DRAFT: Draft = { subject: '', body: '', amend: false };

export const draftKey = (key: string): string => `braid.draft.${key}`;

export function parseDraft(raw: string | null): Draft {
  try {
    const v = JSON.parse(raw ?? '') as Partial<Draft>;
    const text = (x: unknown): string => (typeof x === 'string' ? x : '');
    return { subject: text(v.subject), body: text(v.body), amend: v.amend === true };
  } catch {
    return { ...NO_DRAFT };
  }
}

/** The last messages committed in this repo, newest first. */
const RECENT = 'braid.recent-messages';
export function recentMessages(repo: string): string[] {
  try {
    const all = JSON.parse(localStorage.getItem(RECENT) ?? '{}') as Record<string, string[]>;
    return all[repo] ?? [];
  } catch {
    return [];
  }
}

export function rememberMessage(repo: string, message: string): void {
  try {
    const all = JSON.parse(localStorage.getItem(RECENT) ?? '{}') as Record<string, string[]>;
    const list = [message, ...(all[repo] ?? []).filter((m) => m !== message)].slice(0, 20);
    all[repo] = list;
    localStorage.setItem(RECENT, JSON.stringify(all));
  } catch {
    // Not remembered; nothing else changes.
  }
}

/** Subject and description as one commit message. */
export function joinMessage(subject: string, body: string): string {
  const s = subject.trim();
  const b = body.replace(/\s+$/, '');
  return b.trim() ? `${s}\n\n${b}` : s;
}

export function splitMessage(message: string): { subject: string; body: string } {
  const [first = '', ...rest] = message.replace(/\r\n/g, '\n').split('\n');
  return { subject: first, body: rest.join('\n').replace(/^\n+/, '') };
}

/** The box as it starts: git's template, or empty. */
export function startOf(help: MessageHelp | null): { subject: string; body: string } {
  return splitMessage(help?.template?.text ?? '');
}

const blank = (d: { subject: string; body: string }): boolean => !d.subject.trim() && !d.body.trim();

/** Nothing written yet: empty, or the template as it came. */
export function unwritten(d: { subject: string; body: string }, help: MessageHelp | null): boolean {
  const s = startOf(help);
  return blank(d) || (d.subject === s.subject && d.body === s.body);
}

/** Why this can't be committed as it is, about the message alone. Like
 * git, a template that nobody filled in isn't a message. */
export function messageGap(d: { subject: string; body: string }, help: MessageHelp | null): string | null {
  if (!blank(d) && unwritten(d, help)) return 'This is the commit template as it came. Fill it in to commit.';
  return d.subject.trim() ? null : 'Write a subject first.';
}

/** Past messages to start from: those written here first, then the
 * branch's, each once. */
export function pastMessages(here: string[], branch: string[]): { label: string; messages: string[] }[] {
  const mine = here.map((m) => m.trim()).filter(Boolean);
  const theirs = branch.filter((m) => !mine.includes(m.trim()));
  return [
    { label: 'Written in this browser', messages: mine },
    { label: 'On this branch', messages: theirs },
  ].filter((g) => g.messages.length);
}
