import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { render, type Tokens } from '../scripts/tokens-render.ts';

const read = (rel: string) => readFileSync(new URL(rel, import.meta.url), 'utf8');

describe('design tokens', () => {
  const tokens = JSON.parse(read('../../docs/design/tokens.json')) as Tokens;

  it('tokens.css is generated from the current tokens.json', () => {
    expect(read('../src/styles/tokens.css')).toBe(render(tokens));
  });

  it('defines every colour for both themes', () => {
    const css = render(tokens);
    for (const c of tokens.color.tokens) expect(css.match(new RegExp(`--${c.name}:`, 'g'))?.length).toBe(3);
  });

  it('components.css uses no raw type sizes', () => {
    const fonts = read('../../docs/design/components.css').match(/font:[^;]*;/g) ?? [];
    expect(fonts.filter((f) => /\d+px/.test(f))).toEqual([]);
  });

  it('the UI sets no raw colours outside the generated tokens', () => {
    const files = [
      '../src/App.svelte',
      '../src/styles/app.css',
      '../src/lib/components/MapView.svelte',
      '../src/lib/components/TopBar.svelte',
      '../src/lib/components/Legend.svelte',
      '../src/lib/components/ZoomControls.svelte',
      '../src/lib/components/DetailsPanel.svelte',
      '../src/lib/components/CommandPalette.svelte',
      '../src/lib/components/StatusLayer.svelte',
      '../src/lib/components/Mark.svelte',
    ];
    for (const f of files) {
      const styles = read(f).replace(/<script[\s\S]*?<\/script>/g, '');
      expect(styles.match(/#[0-9a-f]{3,8}\b|rgba?\(/gi) ?? [], f).toEqual([]);
    }
  });
});
