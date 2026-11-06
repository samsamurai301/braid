export type Kind = 'workspace' | 'group' | 'repo' | 'package' | 'folder' | 'file';

/** x, y, width, height in world units. */
export type Rect = [number, number, number, number];

/** One map node, as braid-stream sends it. */
export interface MapNode {
  id: string;
  kind: Kind;
  parent: string | null;
  name: string;
  path: string;
  lines: number;
  files: number;
  /** Lines changed in the last 24 hours, summed for containers. */
  changes: number;
  binary: boolean;
  /** Children on the server, loaded or not. */
  kids: number;
  rect: Rect;
  /** Lines written by agents; by agents, then changed by a person; by people
   * (on evidence). Summed for containers. The rest of `lines` is unknown. */
  ai: number;
  mixed: number;
  human: number;
}

export type ServerMsg =
  | { t: 'snapshot'; ws: string; version: number; root: string; world: [number, number]; nodes: MapNode[] }
  | { t: 'diff'; ws: string; from: number; to: number; upserts: MapNode[]; removes: string[] }
  | { t: 'nodes'; ws: string; version: number; nodes: MapNode[] }
  | { t: 'error'; message: string };

export type ClientMsg =
  | { t: 'subscribe'; ws: string; open: string[]; since: number | null }
  | { t: 'open'; ids: string[] }
  | { t: 'close'; ids: string[] };

export interface RepoInfo {
  id: string;
  name: string;
  path: string;
  branch: string | null;
  sha: string | null;
  error: string | null;
  files: number;
  changes: number;
}

export interface WorkspaceInfo {
  id: string;
  name: string;
  root: string;
  version: number;
  files: number;
  lines: number;
  changes: number;
  repos: RepoInfo[];
}

export interface Hit {
  id: string;
  kind: Kind;
  name: string;
  path: string;
  lineage: string[];
}

export interface Commit {
  sha: string;
  author: string;
  time: number;
  subject: string;
}

export interface NodeDetails {
  node: MapNode;
  path: string;
  lineage: { id: string; name: string; kind: Kind }[];
  commits: Commit[];
}

export const isContainer = (k: Kind): boolean => k !== 'file';
