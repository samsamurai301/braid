// Arrow keys move between siblings by where they sit on the map.

import type { Rect } from '../types.ts';

export type Dir = 'left' | 'right' | 'up' | 'down';

export function neighbor(from: Rect, candidates: { id: string; rect: Rect }[], dir: Dir): string | null {
  const [fx, fy, fw, fh] = from;
  const cx = fx + fw / 2;
  const cy = fy + fh / 2;
  let best: string | null = null;
  let bestScore = Infinity;
  for (const c of candidates) {
    const [x, y, w, h] = c.rect;
    const dx = x + w / 2 - cx;
    const dy = y + h / 2 - cy;
    // Distance along the direction, and off it.
    const along = dir === 'right' ? dx : dir === 'left' ? -dx : dir === 'down' ? dy : -dy;
    const across = dir === 'left' || dir === 'right' ? Math.abs(dy) : Math.abs(dx);
    if (along <= 1e-9) continue;
    // Prefer what is straight ahead: sideways distance counts double.
    const score = along + 2 * across;
    if (score < bestScore) {
      bestScore = score;
      best = c.id;
    }
  }
  return best;
}
