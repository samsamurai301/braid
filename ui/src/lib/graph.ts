// The client's copy of the map: the nodes it has loaded, kept in step
// with the stream. Plain data structures, so they're cheap to test; the
// Svelte store wraps them.

import type { Kind, MapNode, ServerMsg } from './types.ts';

export type ApplyResult = 'ok' | 'gap';

const rank = (k: Kind): number => (k === 'file' ? 1 : 0);

/** Containers first, then by name, as the daemon lays them out. */
export function childOrder(a: MapNode, b: MapNode): number {
  return (
    rank(a.kind) - rank(b.kind) ||
    a.name.toLowerCase().localeCompare(b.name.toLowerCase()) ||
    (a.name < b.name ? -1 : a.name > b.name ? 1 : 0)
  );
}

export class Graph {
  nodes = new Map<string, MapNode>();
  children = new Map<string, Set<string>>();
  root: string | null = null;
  world: [number, number] = [1600, 1000];
  version: number | null = null;
  /** Containers whose children were requested. */
  opened = new Set<string>();

  apply(msg: ServerMsg): ApplyResult {
    switch (msg.t) {
      case 'snapshot':
        this.nodes.clear();
        this.children.clear();
        this.root = msg.root;
        this.world = msg.world;
        this.version = msg.version;
        for (const n of msg.nodes) this.upsert(n);
        // Forget opens the daemon didn't honour (nodes now gone).
        for (const id of this.opened) if (!this.nodes.has(id)) this.opened.delete(id);
        return 'ok';
      case 'nodes':
        for (const n of msg.nodes) this.upsert(n);
        return 'ok';
      case 'diff':
        if (this.version !== null && msg.from > this.version) return 'gap';
        for (const n of msg.upserts) this.upsert(n);
        for (const id of msg.removes) this.remove(id);
        this.version = msg.to;
        return 'ok';
      case 'sessions':
      case 'worktrees':
      case 'overlaps':
      case 'heat':
      case 'repo':
      case 'activity':
      case 'error':
        return 'ok';
    }
  }

  get(id: string | null | undefined): MapNode | undefined {
    return id ? this.nodes.get(id) : undefined;
  }

  kids(id: string): MapNode[] {
    const set = this.children.get(id);
    if (!set) return [];
    const out: MapNode[] = [];
    for (const k of set) {
      const n = this.nodes.get(k);
      if (n) out.push(n);
    }
    return out.sort(childOrder);
  }

  /** Root first, ending with the node itself. */
  lineage(id: string): MapNode[] {
    const out: MapNode[] = [];
    let cur = this.nodes.get(id);
    while (cur) {
      out.push(cur);
      cur = cur.parent ? this.nodes.get(cur.parent) : undefined;
    }
    return out.reverse();
  }

  /** A group is drawn only when the workspace has more than one. */
  groupHidden(): boolean {
    return !!this.root && (this.children.get(this.root)?.size ?? 0) <= 1;
  }

  /** Nesting depth as drawn: the workspace is 0, and a hidden group isn't counted. */
  depth(id: string): number {
    let d = 0;
    let cur = this.nodes.get(id);
    const hidden = this.groupHidden();
    while (cur?.parent) {
      if (!(cur.kind === 'group' && hidden)) d++;
      cur = this.nodes.get(cur.parent);
    }
    return d;
  }

  /** "repo/path" for code nodes, the name otherwise. */
  displayPath(id: string): string {
    const n = this.nodes.get(id);
    if (!n) return '';
    if (n.kind === 'package' || n.kind === 'folder' || n.kind === 'file') {
      const repo = this.lineage(id).find((x) => x.kind === 'repo');
      return repo ? `${repo.name}/${n.path}` : n.path;
    }
    return n.name;
  }

  private upsert(n: MapNode): void {
    const old = this.nodes.get(n.id);
    if (old?.parent && old.parent !== n.parent) this.children.get(old.parent)?.delete(n.id);
    this.nodes.set(n.id, n);
    if (n.parent) {
      let set = this.children.get(n.parent);
      if (!set) {
        set = new Set();
        this.children.set(n.parent, set);
      }
      set.add(n.id);
    }
  }

  private remove(id: string): void {
    const n = this.nodes.get(id);
    if (!n) return;
    for (const kid of this.children.get(id) ?? []) this.remove(kid);
    this.children.delete(id);
    if (n.parent) this.children.get(n.parent)?.delete(id);
    this.nodes.delete(id);
    this.opened.delete(id);
  }
}
