// Reads the map colours from the design tokens (CSS variables), so the
// renderer follows the theme and never hard-codes a colour.

export type RGBA = [number, number, number, number];

export interface Palette {
  surface: RGBA;
  sunken: RGBA;
  raised: RGBA;
  regionA: RGBA;
  regionB: RGBA;
  line: RGBA;
  lineStrong: RGBA;
  accent: RGBA;
  warn: RGBA;
  crit: RGBA;
  ink: RGBA;
  lens: [RGBA, RGBA, RGBA, RGBA, RGBA];
  human: RGBA;
  ai: RGBA;
  mixed: RGBA;
  unknown: RGBA;
}

export function parseColor(value: string): RGBA {
  const v = value.trim();
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(v);
  if (hex?.[1]) {
    const h = hex[1].length === 3 ? [...hex[1]].map((c) => c + c).join('') : hex[1];
    const n = parseInt(h, 16);
    return [((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255, 1];
  }
  const rgb = /^rgba?\(([^)]+)\)$/i.exec(v);
  if (rgb?.[1]) {
    const parts = rgb[1].split(/[\s,/]+/).filter(Boolean).map(Number);
    return [(parts[0] ?? 0) / 255, (parts[1] ?? 0) / 255, (parts[2] ?? 0) / 255, parts[3] ?? 1];
  }
  return [0, 0, 0, 1];
}

export function readPalette(el: Element = document.documentElement): Palette {
  const css = getComputedStyle(el);
  const c = (name: string) => parseColor(css.getPropertyValue(`--${name}`));
  return {
    surface: c('surface'),
    sunken: c('surface-sunken'),
    raised: c('surface-raised'),
    regionA: c('region-a'),
    regionB: c('region-b'),
    line: c('line'),
    lineStrong: c('line-strong'),
    accent: c('accent'),
    warn: c('warn'),
    crit: c('crit'),
    ink: c('ink'),
    lens: [c('lens-1'), c('lens-2'), c('lens-3'), c('lens-4'), c('lens-5')],
    human: c('human'),
    ai: c('ai'),
    mixed: c('mixed'),
    unknown: c('unknown'),
  };
}

export const css = (c: RGBA): string =>
  `rgba(${Math.round(c[0] * 255)}, ${Math.round(c[1] * 255)}, ${Math.round(c[2] * 255)}, ${c[3]})`;
