// World units to CSS pixels: screen = (world - origin) * scale.

import type { Rect } from '../types.ts';

export interface View {
  x: number;
  y: number;
  scale: number;
}

export class Camera implements View {
  x = 0;
  y = 0;
  scale = 1;
  width = 1;
  height = 1;
  minScale = 0.01;
  maxScale = 1e6;

  toScreen(wx: number, wy: number): [number, number] {
    return [(wx - this.x) * this.scale, (wy - this.y) * this.scale];
  }

  toWorld(sx: number, sy: number): [number, number] {
    return [sx / this.scale + this.x, sy / this.scale + this.y];
  }

  /** The view that shows `rect` with `margin` (a share of the viewport)
   * around it, clear of the `covered` pixels at the left edge. */
  framing(rect: Rect, margin = 0.04, covered = 0): View {
    const [x, y, w, h] = rect;
    const usableW = (this.width - covered) * (1 - 2 * margin);
    const usableH = this.height * (1 - 2 * margin);
    const scale = clamp(Math.min(usableW / Math.max(w, 1e-9), usableH / Math.max(h, 1e-9)), this.minScale, this.maxScale);
    return {
      scale,
      x: x + w / 2 - (this.width + covered) / 2 / scale,
      y: y + h / 2 - this.height / 2 / scale,
    };
  }

  /** Zooms by `factor`, keeping the world point under (sx, sy) fixed. */
  zoomAround(sx: number, sy: number, factor: number): View {
    const [wx, wy] = this.toWorld(sx, sy);
    const scale = clamp(this.scale * factor, this.minScale, this.maxScale);
    return { scale, x: wx - sx / scale, y: wy - sy / scale };
  }

  set(v: View): void {
    this.x = v.x;
    this.y = v.y;
    this.scale = v.scale;
  }

  /** The visible world rectangle. */
  visible(): Rect {
    return [this.x, this.y, this.width / this.scale, this.height / this.scale];
  }
}

export function clamp(v: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, v));
}

/** Interpolates two views: zoom in log space, centre linearly. */
export function lerpView(a: View, b: View, t: number, width: number, height: number): View {
  const scale = Math.exp(Math.log(a.scale) + (Math.log(b.scale) - Math.log(a.scale)) * t);
  const ca = [a.x + width / 2 / a.scale, a.y + height / 2 / a.scale];
  const cb = [b.x + width / 2 / b.scale, b.y + height / 2 / b.scale];
  const cx = (ca[0] ?? 0) + ((cb[0] ?? 0) - (ca[0] ?? 0)) * t;
  const cy = (ca[1] ?? 0) + ((cb[1] ?? 0) - (ca[1] ?? 0)) * t;
  return { scale, x: cx - width / 2 / scale, y: cy - height / 2 / scale };
}

export const easeOut = (t: number): number => 1 - Math.pow(1 - t, 3);
