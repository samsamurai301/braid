// Dropping one branch onto another in the sidebar (Fork: drag to merge or
// rebase): what the drop can do, worded for the menu it opens.

export interface Dragged {
  /** `feat/x`, or `origin/feat/x` for a remote branch. */
  name: string;
  remote: boolean;
}

export interface DropTarget {
  name: string;
  current: boolean;
  /** Checked out in another worktree, at this path. */
  worktree: string | null;
}

export type DropAction = 'merge' | 'rebase' | 'checkout-merge' | 'checkout-rebase' | 'ff';

export interface DropChoice {
  action: DropAction;
  label: string;
}

/** The MIME type a dragged branch travels under. */
export const DRAG_TYPE = 'application/x-braid-branch';

/** What dropping `x` on `y` can do, or why nothing. */
export function dropChoices(x: Dragged, y: DropTarget): { choices: DropChoice[]; reason: string | null } {
  if (!x.remote && x.name === y.name) return { choices: [], reason: null };
  if (y.current) {
    return {
      choices: [
        { action: 'merge', label: `Merge ${x.name} into ${y.name}…` },
        { action: 'rebase', label: `Rebase ${y.name} onto ${x.name}…` },
      ],
      reason: null,
    };
  }
  if (y.worktree) {
    return {
      choices: [],
      reason: `${y.name} is checked out in another worktree (${y.worktree}): merge or rebase it there.`,
    };
  }
  return {
    choices: [
      { action: 'checkout-merge', label: `Check out ${y.name}, then merge ${x.name} into it…` },
      { action: 'checkout-rebase', label: `Check out ${y.name}, then rebase it onto ${x.name}…` },
      { action: 'ff', label: `Fast-forward ${y.name} to ${x.name}` },
    ],
    reason: null,
  };
}

/** Reads a dragged branch back from a drop, or null for anything else. */
export function readDragged(raw: string): Dragged | null {
  try {
    const v = JSON.parse(raw) as Partial<Dragged>;
    if (typeof v.name !== 'string' || !v.name) return null;
    return { name: v.name, remote: v.remote === true };
  } catch {
    return null;
  }
}
