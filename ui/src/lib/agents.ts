// Agent sessions in words and places: the copy the fleet, the inbox and
// the map markers use, and where on the map a marker goes.

import type { Graph } from './graph.ts';
import type { Session } from './types.ts';

/** The one- or two-word state badge (04-design.md, Badge). */
export function stateLabel(s: Session): string {
  switch (s.state) {
    case 'waiting':
      return 'Needs you';
    case 'ready':
      return 'Finished';
    case 'working':
      return 'Working';
    case 'idle':
      return 'Idle';
    case 'ended':
      return s.guessed ? 'Gone quiet' : 'Ended';
  }
}

/** The state in words, for accessible names. */
export function stateWords(s: Session): string {
  switch (s.state) {
    case 'waiting':
      return s.reason === 'input' ? 'waiting for your input' : 'waiting for permission';
    case 'ready':
      return 'finished its turn';
    case 'working':
      return 'working';
    case 'idle':
      return 'idle';
    case 'ended':
      return s.guessed ? 'silent for 30 minutes, probably closed' : 'ended';
  }
}

/** `bd-agent` plus its state modifier. Waiting comes first: that agent is
 * stopped until you answer, a conflict only gets worse. */
export function markerClass(s: Session, conflict = false): string {
  if (s.state === 'waiting') return 'bd-agent bd-agent--waiting';
  if (conflict) return 'bd-agent bd-agent--conflict';
  if (s.state === 'ready' || s.state === 'idle' || s.state === 'ended') return 'bd-agent bd-agent--done';
  return 'bd-agent';
}

/** Where it works: the worktree if it has one, else the repo. */
export function place(s: Session): string {
  return s.worktree ?? s.repo_name ?? s.cwd.split('/').filter(Boolean).pop() ?? 'this workspace';
}

/** "Claude Code in web, waiting for permission" (04-design.md, AgentMarker). */
export function accessibleName(s: Session, conflict = false): string {
  return `${s.name} in ${place(s)}, ${stateWords(s)}${conflict ? ', in a conflict' : ''}`;
}

/** What an inbox item says is needed. */
export function needs(s: Session): string {
  if (s.state === 'waiting') return s.summary ?? (s.reason === 'input' ? 'Waiting for your input' : 'Wants your permission');
  if (s.state === 'ready') return 'Finished its turn';
  return stateLabel(s);
}

/** "web · braid/cart · src/useCart.ts"; without the file where the files
 * are listed anyway. */
export function context(s: Session, file = true): string {
  const parts: string[] = [];
  if (s.repo_name) parts.push(s.repo_name);
  if (s.worktree) parts.push(`worktree ${s.worktree}`);
  else if (s.branch) parts.push(s.branch);
  if (file && s.file) parts.push(s.file);
  return parts.join(' · ') || s.cwd;
}

/** A model as people say it: "Opus 5.6" for `claude-opus-5-6`. An ID in
 * another shape stays as the agent reported it. */
export function modelName(id: string): string {
  const m = /^claude-([a-z])([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?$/.exec(id);
  return m ? `${m[1]?.toUpperCase()}${m[2]} ${m[3]}${m[4] ? `.${m[4]}` : ''}` : id;
}

/** "Claude Code · Opus 5.6" */
export function title(s: { name: string; model?: string | null }): string {
  return s.model ? `${s.name} · ${modelName(s.model)}` : s.name;
}

/** "4 min", "2 h 5 min". */
export function duration(ms: number): string {
  const min = Math.max(0, Math.floor(ms / 60_000));
  if (min < 1) return 'under a minute';
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  const rest = min % 60;
  return rest ? `${h} h ${rest} min` : `${h} h`;
}

/** Inbox first, newest first: what needs the person most. */
export function inboxOrder(list: Session[]): Session[] {
  return list.filter((s) => s.inbox).sort((a, b) => b.since - a.since);
}

/** Live sessions first, then by start, newest first. */
export function fleetOrder(list: Session[]): Session[] {
  const rank = (s: Session) => (s.state === 'ended' ? 1 : 0);
  return [...list].sort((a, b) => rank(a) - rank(b) || b.started - a.started);
}

/** Markers smaller than this on screen move up to the parent region. */
export const MARKER_MIN_PX = 24;

/**
 * The region a session's marker sits on: the deepest node of its target
 * that is loaded and at least MARKER_MIN_PX on screen, so at far zoom it
 * shows on the repo and at close zoom on the file itself.
 */
export function markerHost(graph: Graph, s: Session, sidePx: (id: string) => number): string | null {
  let host: string | null = null;
  for (const id of s.target) {
    const n = graph.get(id);
    if (!n || n.kind === 'workspace') continue;
    if (n.kind === 'group' && graph.groupHidden()) continue;
    if (host && sidePx(id) < MARKER_MIN_PX) break;
    host = id;
  }
  return host;
}
