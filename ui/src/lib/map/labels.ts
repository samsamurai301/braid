// Picks which label plates to draw: culled by space, most important first,
// never overlapping. Pure, so it's tested without a canvas.

export interface LabelCandidate {
  id: string;
  text: string;
  /** Region's top-left and size in CSS px. */
  x: number;
  y: number;
  w: number;
  h: number;
  repo: boolean;
  /** Higher wins when space is short. */
  priority: number;
}

export interface PlacedLabel {
  id: string;
  text: string;
  x: number;
  y: number;
  w: number;
  h: number;
  repo: boolean;
}

export const PLATE_INSET = 4;
export const PLATE_PAD_X = 4;
export const PLATE_H = 16;
export const REPO_PLATE_H = 18;
/** A file's name shows once its tile is about this wide. */
export const MIN_FILE_LABEL_W = 48;
export const MIN_LABEL_H = 18;

/**
 * `measure` returns the text width in px for a candidate's font.
 * `fit` shortens text to a width, with an ellipsis.
 */
export function placeLabels(
  candidates: LabelCandidate[],
  measure: (text: string, repo: boolean) => number,
  fit: (text: string, repo: boolean, max: number) => string,
  max = 600,
): PlacedLabel[] {
  const sorted = [...candidates].sort((a, b) => b.priority - a.priority);
  const placed: PlacedLabel[] = [];
  for (const c of sorted) {
    if (placed.length >= max) break;
    const h = c.repo ? REPO_PLATE_H : PLATE_H;
    const room = c.w - 2 * PLATE_INSET;
    if (room < 24 || c.h < h + PLATE_INSET) continue;
    let text = c.text;
    let w = measure(text, c.repo) + 2 * PLATE_PAD_X;
    if (w > room) {
      text = fit(text, c.repo, room - 2 * PLATE_PAD_X);
      if (!text) continue;
      w = measure(text, c.repo) + 2 * PLATE_PAD_X;
    }
    const box = { id: c.id, text, x: c.x + PLATE_INSET, y: c.y + PLATE_INSET, w, h, repo: c.repo };
    if (placed.some((p) => overlaps(p, box))) continue;
    placed.push(box);
  }
  return placed;
}

function overlaps(a: PlacedLabel, b: PlacedLabel): boolean {
  return a.x < b.x + b.w + 2 && b.x < a.x + a.w + 2 && a.y < b.y + b.h + 2 && b.y < a.y + a.h + 2;
}
