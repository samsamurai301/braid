// Trees for the Repository view: the sidebar of refs (branches in folders
// by `/`, remotes, tags, stashes, worktrees, submodules) and file lists
// shown as folders.

import type { Branch, Flow, FlowKind, Lfs, Refs, RemoteBranch, Stash, Submodule, Tag, WorktreeRef } from './types.ts';

export type NodeKind =
  | 'changes'
  | 'history'
  | 'section'
  | 'folder'
  | 'branch'
  | 'remote'
  | 'remote-branch'
  | 'tag'
  | 'stash'
  | 'worktree'
  | 'submodule'
  | 'lfs-pattern'
  | 'lfs-file'
  | 'flow';

export type NodeData =
  | { kind: 'branch'; branch: Branch }
  | { kind: 'remote'; name: string; fetch_url: string; push_url: string }
  | { kind: 'remote-branch'; branch: RemoteBranch }
  | { kind: 'tag'; tag: Tag }
  | { kind: 'stash'; stash: Stash }
  | { kind: 'worktree'; worktree: WorktreeRef }
  | { kind: 'submodule'; submodule: Submodule }
  | { kind: 'section'; name: 'branches' | 'lfs' | 'flow' | 'other' }
  | { kind: 'lfs-pattern'; pattern: string }
  | { kind: 'lfs-file'; path: string; downloaded: boolean }
  | { kind: 'flow'; flow: FlowKind; name: string; branch: string }
  | { kind: 'none' };

export interface TreeNode {
  id: string;
  label: string;
  kind: NodeKind;
  /** 1 for top-level rows. */
  level: number;
  children: TreeNode[];
  data: NodeData;
  /** A count shown after the label. */
  count?: number;
}

const none: NodeData = { kind: 'none' };

/** Natural version order, newest first: v1.10 above v1.9. */
export function versionSort(names: string[]): string[] {
  return [...names].sort((a, b) => b.localeCompare(a, 'en', { numeric: true, sensitivity: 'base' }));
}

/** Leaves grouped into folders by `/` in their names. Folders first, then
 * leaves, each alphabetical. */
export function folderize<T>(
  items: T[],
  name: (t: T) => string,
  leaf: (t: T, label: string, level: number) => TreeNode,
  idPrefix: string,
  level: number,
  sort = true,
): TreeNode[] {
  const folders = new Map<string, T[]>();
  const leaves: T[] = [];
  for (const it of items) {
    const n = name(it);
    const slash = n.indexOf('/');
    if (slash > 0 && slash < n.length - 1) {
      const head = n.slice(0, slash);
      const list = folders.get(head) ?? [];
      list.push(it);
      folders.set(head, list);
    } else leaves.push(it);
  }
  const out: TreeNode[] = [];
  const folderNames = [...folders.keys()];
  if (sort) folderNames.sort((a, b) => a.localeCompare(b));
  for (const f of folderNames) {
    const inner = folders.get(f) ?? [];
    const strip = (t: T): string => name(t).slice(f.length + 1);
    out.push({
      id: `${idPrefix}${f}/`,
      label: f,
      kind: 'folder',
      level,
      data: none,
      count: inner.length,
      children: folderize(inner, strip, leaf, `${idPrefix}${f}/`, level + 1, sort),
    });
  }
  const sortedLeaves = sort ? [...leaves].sort((a, b) => name(a).localeCompare(name(b))) : leaves;
  for (const it of sortedLeaves) out.push(leaf(it, name(it), level));
  return out;
}

function matches(label: string, q: string): boolean {
  return !q || label.toLowerCase().includes(q);
}

/** Keeps leaves matching the filter, and the folders and sections that
 * hold them. */
function prune(nodes: TreeNode[], q: string): TreeNode[] {
  if (!q) return nodes;
  const out: TreeNode[] = [];
  for (const n of nodes) {
    if (n.children.length) {
      const kids = prune(n.children, q);
      if (kids.length) out.push({ ...n, children: kids });
      else if (n.kind !== 'section' && n.kind !== 'folder' && matches(n.label, q)) out.push({ ...n, children: [] });
    } else if (n.kind !== 'section' && n.kind !== 'folder' && matches(n.id.replace(/^[a-z]+:/, ''), q)) {
      out.push(n);
    }
  }
  return out;
}

export interface SidebarInput {
  refs: Refs;
  /** Changed files in the working tree, for "Local changes". */
  changes: number;
  filter: string;
  /** Git LFS, when braidd reports it installed or the repo has patterns. */
  lfs?: Lfs | null;
  /** Git Flow, when it's set up. */
  flow?: Flow | null;
}

/** The sidebar: Local changes, All commits, then one section per kind of
 * ref. Empty sections are left out, except Branches. */
export function sidebar({ refs, changes, filter, lfs = null, flow = null }: SidebarInput): TreeNode[] {
  const q = filter.trim().toLowerCase();
  const fixed: TreeNode[] = [
    { id: 'changes', label: 'Local changes', kind: 'changes', level: 1, children: [], data: none, count: changes },
    { id: 'history', label: 'All commits', kind: 'history', level: 1, children: [], data: none },
  ];
  const branches = folderize(
    refs.branches,
    (b) => b.name,
    (b, label, level) => ({ id: `b:${b.name}`, label, kind: 'branch', level, children: [], data: { kind: 'branch', branch: b } }),
    'b:',
    2,
  );
  const remotes = refs.remotes.map(
    (r): TreeNode => ({
      id: `r:${r.name}`,
      label: r.name,
      kind: 'remote',
      level: 2,
      data: { kind: 'remote', name: r.name, fetch_url: r.fetch_url, push_url: r.push_url },
      count: r.branches.length,
      children: folderize(
        r.branches,
        (b) => b.name,
        (b, label, level) => ({
          id: `rb:${b.full}`,
          label,
          kind: 'remote-branch',
          level,
          children: [],
          data: { kind: 'remote-branch', branch: b },
        }),
        `rb:${r.name}/`,
        3,
      ),
    }),
  );
  const tagOrder = versionSort(refs.tags.map((t) => t.name));
  const tagsByName = new Map(refs.tags.map((t) => [t.name, t]));
  const tags = folderize(
    tagOrder.map((n) => tagsByName.get(n) as Tag),
    (t) => t.name,
    (t, label, level) => ({ id: `t:${t.name}`, label, kind: 'tag', level, children: [], data: { kind: 'tag', tag: t } }),
    't:',
    2,
    false,
  );
  const stashes = refs.stashes.map(
    (s): TreeNode => ({
      // The commit too: an index names another stash once one is added.
      id: `s:${s.index}:${s.sha}`,
      label: s.message || `stash@{${s.index}}`,
      kind: 'stash',
      level: 2,
      children: [],
      data: { kind: 'stash', stash: s },
    }),
  );
  const worktrees = refs.worktrees.map(
    (w): TreeNode => ({
      id: `w:${w.path}`,
      label: w.main ? `${basename(w.path)} (main)` : basename(w.path),
      kind: 'worktree',
      level: 2,
      children: [],
      data: { kind: 'worktree', worktree: w },
    }),
  );
  const submodules = refs.submodules.map(
    (s): TreeNode => ({
      id: `m:${s.path}`,
      label: s.path,
      kind: 'submodule',
      level: 2,
      children: [],
      data: { kind: 'submodule', submodule: s },
    }),
  );
  const section = (id: string, label: string, children: TreeNode[], count: number): TreeNode => ({
    id,
    label,
    kind: 'section',
    level: 1,
    children,
    data: {
      kind: 'section',
      name: id === 'sec:branches' ? 'branches' : id === 'sec:lfs' ? 'lfs' : id === 'sec:flow' ? 'flow' : 'other',
    },
    count,
  });
  const sections: TreeNode[] = [section('sec:branches', 'Branches', branches, refs.branches.length)];
  if (flow?.initialized) {
    const active = flow.active.map(
      (a): TreeNode => ({
        id: `f:${a.branch}`,
        label: `${a.kind}: ${a.name}`,
        kind: 'flow',
        level: 2,
        children: [],
        data: { kind: 'flow', flow: a.kind, name: a.name, branch: a.branch },
      }),
    );
    sections.push(section('sec:flow', 'Git Flow', active, active.length));
  }
  if (remotes.length) sections.push(section('sec:remotes', 'Remotes', remotes, refs.remotes.length));
  if (tags.length) sections.push(section('sec:tags', 'Tags', tags, refs.tags.length));
  if (stashes.length) sections.push(section('sec:stashes', 'Stashes', stashes, refs.stashes.length));
  if (worktrees.length > 1) sections.push(section('sec:worktrees', 'Worktrees', worktrees, worktrees.length));
  if (submodules.length) sections.push(section('sec:submodules', 'Submodules', submodules, submodules.length));
  if (lfs && (lfs.installed || lfs.patterns.length)) {
    const patterns = lfs.patterns.map(
      (p): TreeNode => ({ id: `lp:${p}`, label: p, kind: 'lfs-pattern', level: 2, children: [], data: { kind: 'lfs-pattern', pattern: p } }),
    );
    const missing = lfs.files.filter((f) => !f.downloaded).length;
    const files: TreeNode[] = lfs.files.length
      ? [
          {
            id: 'lf:files',
            label: missing ? `${lfs.files.length} files, ${missing} not downloaded` : `${lfs.files.length} files`,
            kind: 'lfs-file',
            level: 2,
            children: [],
            data: { kind: 'lfs-file', path: '', downloaded: missing === 0 },
          },
        ]
      : [];
    sections.push(section('sec:lfs', lfs.installed ? 'Git LFS' : 'Git LFS (not set up)', [...patterns, ...files], lfs.patterns.length));
  }
  return [...fixed, ...prune(sections, q)];
}

/** The rows a person can see: nodes in order, children of open nodes. With
 * a filter, everything that matched is open. */
export function visible(nodes: TreeNode[], open: Set<string>, all = false): TreeNode[] {
  const out: TreeNode[] = [];
  const walk = (list: TreeNode[]): void => {
    for (const n of list) {
      out.push(n);
      if (n.children.length && (all || open.has(n.id))) walk(n.children);
    }
  };
  walk(nodes);
  return out;
}

/** The parent of a visible row, for ArrowLeft. */
export function parentOf(rows: TreeNode[], i: number): number {
  const n = rows[i];
  if (!n) return -1;
  for (let j = i - 1; j >= 0; j--) if ((rows[j]?.level ?? 0) < n.level) return j;
  return -1;
}

export function basename(p: string): string {
  const parts = p.replace(/\/+$/, '').split('/');
  return parts[parts.length - 1] || p;
}

/** A folder in a file tree, or a file. */
export interface FileNode<T> {
  /** Folder path or file path. */
  id: string;
  name: string;
  depth: number;
  file: T | null;
  children: FileNode<T>[];
}

/** Files as nested folders; a folder with only one folder inside is shown
 * as one row (`src/lib`). */
export function fileTree<T>(files: T[], pathOf: (t: T) => string): FileNode<T>[] {
  interface Dir {
    dirs: Map<string, Dir>;
    files: { name: string; file: T }[];
  }
  const root: Dir = { dirs: new Map(), files: [] };
  for (const f of files) {
    const parts = pathOf(f).split('/');
    const name = parts.pop() ?? '';
    let d = root;
    for (const p of parts) {
      let next = d.dirs.get(p);
      if (!next) {
        next = { dirs: new Map(), files: [] };
        d.dirs.set(p, next);
      }
      d = next;
    }
    d.files.push({ name, file: f });
  }
  const build = (d: Dir, prefix: string, depth: number): FileNode<T>[] => {
    const out: FileNode<T>[] = [];
    for (const name of [...d.dirs.keys()].sort((a, b) => a.localeCompare(b))) {
      let label = name;
      let dir = d.dirs.get(name) as Dir;
      let path = prefix + name;
      while (dir.files.length === 0 && dir.dirs.size === 1) {
        const [only, inner] = [...dir.dirs.entries()][0] as [string, Dir];
        label += `/${only}`;
        path += `/${only}`;
        dir = inner;
      }
      out.push({ id: `${path}/`, name: label, depth, file: null, children: build(dir, `${path}/`, depth + 1) });
    }
    for (const f of [...d.files].sort((a, b) => a.name.localeCompare(b.name))) {
      out.push({ id: prefix + f.name, name: f.name, depth, file: f.file, children: [] });
    }
    return out;
  };
  return build(root, '', 0);
}

/** A file tree flattened in reading order. */
export function flattenFiles<T>(nodes: FileNode<T>[]): FileNode<T>[] {
  const out: FileNode<T>[] = [];
  const walk = (list: FileNode<T>[]): void => {
    for (const n of list) {
      out.push(n);
      walk(n.children);
    }
  };
  walk(nodes);
  return out;
}
