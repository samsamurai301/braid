import { describe, expect, it } from 'vitest';
import { Camera, lerpView } from '../src/lib/map/camera.ts';
import { placeLabels, type LabelCandidate } from '../src/lib/map/labels.ts';
import { changeStep } from '../src/lib/map/lens.ts';
import { neighbor } from '../src/lib/map/nav.ts';
import { parseColor } from '../src/lib/map/palette.ts';
import type { Rect } from '../src/lib/types.ts';

describe('the Changes lens', () => {
  it('steps up with more lines, and shows nothing for none', () => {
    expect([0, 1, 4, 5, 19, 20, 79, 80, 319, 320, 99999].map(changeStep)).toEqual([0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5]);
  });
});

describe('labels', () => {
  const measure = (t: string) => t.length * 6;
  const fit = (t: string, _repo: boolean, max: number) => {
    const n = Math.floor(max / 6) - 1;
    return n >= 2 ? `${t.slice(0, n)}…` : '';
  };
  const c = (id: string, x: number, y: number, w: number, h: number, priority: number, text = id): LabelCandidate => ({
    id, text, x, y, w, h, priority, repo: false,
  });

  it('keeps the higher-priority label where two would overlap', () => {
    const placed = placeLabels([c('low', 0, 0, 200, 100, 1), c('high', 2, 2, 200, 100, 9)], measure, fit);
    expect(placed.map((p) => p.id)).toEqual(['high']);
  });

  it('shortens names to fit their region, and drops what cannot fit', () => {
    const placed = placeLabels(
      [c('long', 0, 0, 80, 40, 1, 'useCartRecovery.ts'), c('tiny', 300, 0, 20, 40, 1), c('flat', 500, 0, 200, 10, 1)],
      measure,
      fit,
    );
    expect(placed).toHaveLength(1);
    expect(placed[0]?.text.endsWith('…')).toBe(true);
    expect(placed[0]?.w).toBeLessThanOrEqual(80 - 8);
  });
});

describe('arrow navigation', () => {
  const grid: { id: string; rect: Rect }[] = [
    { id: 'a', rect: [0, 0, 10, 10] },
    { id: 'b', rect: [10, 0, 10, 10] },
    { id: 'c', rect: [0, 10, 10, 10] },
    { id: 'd', rect: [10, 10, 10, 10] },
  ];
  it('moves to the sibling in that direction', () => {
    const from = grid[0]?.rect ?? [0, 0, 0, 0];
    const rest = grid.slice(1);
    expect(neighbor(from, rest, 'right')).toBe('b');
    expect(neighbor(from, rest, 'down')).toBe('c');
    expect(neighbor(from, rest, 'left')).toBeNull();
    expect(neighbor(from, rest, 'up')).toBeNull();
  });
});

describe('the camera', () => {
  it('frames a rect and keeps the point under the cursor while zooming', () => {
    const cam = new Camera();
    cam.width = 1000;
    cam.height = 500;
    cam.set(cam.framing([0, 0, 1600, 1000], 0));
    expect(cam.scale).toBeCloseTo(0.5);
    const before = cam.toWorld(300, 200);
    cam.set(cam.zoomAround(300, 200, 2.5));
    const after = cam.toWorld(300, 200);
    expect(after[0]).toBeCloseTo(before[0]);
    expect(after[1]).toBeCloseTo(before[1]);
  });

  it('interpolates zoom in log space', () => {
    const mid = lerpView({ x: 0, y: 0, scale: 1 }, { x: 0, y: 0, scale: 100 }, 0.5, 100, 100);
    expect(mid.scale).toBeCloseTo(10);
  });
});

describe('palette', () => {
  it('reads hex and rgb colours', () => {
    expect(parseColor('#0b7a75')).toEqual([11 / 255, 122 / 255, 117 / 255, 1]);
    expect(parseColor(' #fff ')).toEqual([1, 1, 1, 1]);
    expect(parseColor('rgba(0, 0, 0, 0.5)')).toEqual([0, 0, 0, 0.5]);
  });
});
