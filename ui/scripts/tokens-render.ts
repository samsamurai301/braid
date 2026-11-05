// Renders docs/design/tokens.json as CSS custom properties. Pure, so the
// test can check that the committed tokens.css is current.

interface Themed {
  light: string;
  dark: string;
}
interface Named<V> {
  name: string;
  value: V;
}
interface TypeStyle {
  name: string;
  fontSize: string;
  lineHeight: string;
  fontWeight: number;
  letterSpacing?: string;
}
export interface Tokens {
  color: { tokens: Named<Themed>[] };
  type: {
    families: Record<string, string>;
    groups: { family: string; styles: TypeStyle[] }[];
  };
  spacing: { tokens: Named<string>[] };
  radius: { tokens: Named<string>[] };
  stroke: { tokens: Named<string>[] };
  layout: { tokens: Named<string>[] };
  shadow: { tokens: Named<Themed | string>[] };
}

const themed = (v: Themed | string, theme: keyof Themed): string =>
  typeof v === 'string' ? v : v[theme];

export function render(t: Tokens): string {
  const light: string[] = ['color-scheme: light;'];
  const dark: string[] = ['color-scheme: dark;'];

  for (const c of t.color.tokens) {
    light.push(`--${c.name}: ${c.value.light};`);
    dark.push(`--${c.name}: ${c.value.dark};`);
  }
  for (const [family, stack] of Object.entries(t.type.families)) {
    light.push(`--font-${family}: ${stack};`);
  }
  for (const group of t.type.groups) {
    for (const s of group.styles) {
      light.push(`--${s.name}-size: ${s.fontSize};`);
      light.push(`--${s.name}-line: ${s.lineHeight};`);
      light.push(`--${s.name}-weight: ${s.fontWeight};`);
      light.push(`--${s.name}-tracking: ${s.letterSpacing ?? 'normal'};`);
      light.push(
        `--${s.name}: ${s.fontWeight} ${s.fontSize}/${s.lineHeight} var(--font-${group.family});`,
      );
    }
  }
  for (const set of [t.spacing, t.radius, t.stroke, t.layout]) {
    for (const tok of set.tokens) light.push(`--${tok.name}: ${tok.value};`);
  }
  for (const s of t.shadow.tokens) {
    light.push(`--${s.name}: ${themed(s.value, 'light')};`);
    dark.push(`--${s.name}: ${themed(s.value, 'dark')};`);
  }

  const block = (selector: string, decls: string[], indent = '') =>
    `${indent}${selector} {\n${decls.map((d) => `${indent}  ${d}`).join('\n')}\n${indent}}`;

  return [
    '/* Generated from docs/design/tokens.json by ui/scripts/tokens.ts. Do not edit. */',
    '',
    block(':root', light),
    '',
    block(':root[data-theme="dark"]', dark),
    '',
    '@media (prefers-color-scheme: dark) {',
    block(':root:not([data-theme="light"])', dark, '  '),
    '}',
    '',
  ].join('\n');
}
