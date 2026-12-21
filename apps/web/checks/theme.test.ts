import {readdirSync, readFileSync, statSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {describe, expect, it} from 'vitest';

// Original, the built-in theme (ADR 0047 §10), by day and at night. The tests
// in src get CSS imports as empty strings, so these read the stylesheets.
const root = fileURLToPath(new URL('../', import.meta.url));
const read = (path: string) => readFileSync(join(root, path), 'utf8');
const tokens = read('src/styles/tokens.css');

/** The roles of ADR 0047 §2, as the custom properties the host names them by. */
const roles = [
  'canvas', 'surface', 'surface-muted', 'text', 'text-muted', 'line', 'line-strong',
  'primary', 'on-primary', 'hero', 'on-hero', 'link',
  'positive', 'positive-text', 'caution', 'caution-text', 'danger', 'danger-text',
  'rail', 'on-rail',
] as const;
type Role = typeof roles[number];

/** The `--theme-*` values in the first block `selector` opens. */
function themeBlock(selector: RegExp): Partial<Record<Role, string>> {
  const match = selector.exec(tokens);
  if (!match) return {};
  const start = tokens.indexOf('{', match.index + match[0].length - 1);
  let depth = 0;
  let end = start;
  for (; end < tokens.length; end += 1) {
    if (tokens[end] === '{') depth += 1;
    if (tokens[end] === '}' && --depth === 0) break;
  }
  const body = tokens.slice(start, end);
  return Object.fromEntries([...body.matchAll(/--theme-([a-z-]+):\s*([^;]+);/g)].map(([, role, value]) => [role, value?.trim()]));
}

const modes = {
  light: themeBlock(/^:root \{/m),
  dark: themeBlock(/@media \(prefers-color-scheme: dark\) \{\s*:root:not\(\[data-host="external"\]\) \{/),
};

function luminance(hex: string): number {
  const channels = [1, 3, 5].map(index => parseInt(hex.slice(index, index + 2), 16) / 255)
    .map(value => value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4);
  return 0.2126 * (channels[0] ?? 0) + 0.7152 * (channels[1] ?? 0) + 0.0722 * (channels[2] ?? 0);
}

function contrast(foreground: string, background: string): number {
  const [light, dark] = [luminance(foreground), luminance(background)].sort((a, b) => b - a);
  return ((light ?? 0) + 0.05) / ((dark ?? 0) + 0.05);
}

/** ADR 0047 §6, and the danger button the host draws with `canvas` on `danger`. */
const pairs: [Role, Role, number][] = [
  ['text', 'canvas', 4.5], ['text', 'surface', 4.5], ['text', 'surface-muted', 4.5],
  ['text-muted', 'canvas', 4.5], ['text-muted', 'surface', 4.5],
  ['link', 'canvas', 4.5], ['link', 'surface', 4.5],
  ['on-primary', 'primary', 4.5], ['on-hero', 'hero', 4.5], ['on-rail', 'rail', 4.5],
  ['positive-text', 'surface', 4.5], ['caution-text', 'surface', 4.5], ['danger-text', 'surface', 4.5],
  ['canvas', 'danger', 4.5],
  ['line-strong', 'canvas', 3], ['line-strong', 'surface', 3],
  ['primary', 'canvas', 3], ['primary', 'surface', 3],
];

describe('Original, by day and at night', () => {
  for (const [mode, values] of Object.entries(modes)) {
    it(`gives every role a colour (${mode})`, () => {
      for (const role of roles) expect(values[role], `--theme-${role}`).toMatch(/^#[0-9a-f]{6}$/);
    });

    it(`meets WCAG 2.1 AA for every pair (${mode})`, () => {
      const failures = pairs.flatMap(([foreground, background, minimum]) => {
        const ratio = contrast(values[foreground] ?? '#000000', values[background] ?? '#000000');
        return ratio >= minimum ? [] : [`${foreground} on ${background}: ${ratio.toFixed(2)}:1, needs ${minimum}:1`];
      });
      expect(failures).toEqual([]);
    });
  }
});

/** Every stylesheet the app shell ships, except the tokens themselves. */
function stylesheets(directory = join(root, 'src')): string[] {
  return readdirSync(directory).flatMap(name => {
    const path = join(directory, name);
    if (statSync(path).isDirectory()) return stylesheets(path);
    return path.endsWith('.css') && !path.endsWith(join('styles', 'tokens.css')) ? [path] : [];
  });
}

// The external host is a separate, public origin with its own colour schemes
// (`?theme=`); member themes reach the authenticated shell only.
const shellStylesheets = stylesheets().filter(path => !path.includes(join('src', 'external-host')));

describe('a theme reaches every colour', () => {
  it('leaves no colour written into a stylesheet', () => {
    const found = shellStylesheets.flatMap(path => {
      const css = readFileSync(path, 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
      return [...css.matchAll(/#[0-9a-fA-F]{3,8}\b|\brgba?\(|\bhsla?\(/g)].map(match => `${path.slice(root.length)}: ${match[0]}`);
    });
    expect(found).toEqual([]);
  });

  it('reads roles and host tokens, never the palette', () => {
    const found = shellStylesheets.flatMap(path => [...readFileSync(path, 'utf8').matchAll(/var\(--color-[a-z]+-\d+\)/g)].map(match => `${path.slice(root.length)}: ${match[0]}`));
    expect(found).toEqual([]);
  });
});

describe('what the audit found (2026-12-20)', () => {
  it('gives every link the link colour', () => {
    expect(read('src/styles/global.css')).toMatch(/(^|\n)a \{[^}]*color: var\(--text-link\);/);
  });

  it('draws control boundaries in line-strong', () => {
    expect(tokens).toMatch(/--border-control: var\(--theme-line-strong\);/);
    const primitives = read('src/components/ui/primitives.css');
    expect(primitives).toMatch(/\.ui-field__control \{[^}]*border: var\(--border-width\) solid var\(--border-control\);/);
  });
});

// Original is written twice: as the tokens the shell reads, and as the
// definition the validators check (fixtures/themes).
describe('Original in tokens.css and as a definition', () => {
  const definition = JSON.parse(readFileSync(join(root, '../../fixtures/themes/original.json'), 'utf8')) as {light: Record<string, string>; dark: Record<string, string>};

  it('has the same colours in both', () => {
    for (const [mode, values] of Object.entries(modes)) {
      const roles = Object.fromEntries(Object.entries(values).map(([role, value]) => [role.replace(/-/g, '_'), value]));
      expect(roles, mode).toEqual(definition[mode as 'light' | 'dark']);
    }
  });

  it('passes the validator', async () => {
    const {validateTheme} = await import('../src/themes/validate');
    expect(validateTheme(definition)).toBeNull();
  });
});

describe('Original in the shell', () => {
  it('is the same definition as fixtures/themes/original.json', async () => {
    const {ORIGINAL} = await import('../src/themes/original');
    const definition = JSON.parse(readFileSync(join(root, '../../fixtures/themes/original.json'), 'utf8')) as unknown;
    expect(ORIGINAL).toEqual(definition);
  });
});

// Original looks the same whichever mode is chosen: the tokens it falls back
// to when it follows the device are its own definition (review on #408).
describe('Original\'s shape and type in tokens.css', () => {
  const token = (name: string) => new RegExp(`^\\s*--${name}:\\s*([^;]+);`, 'm').exec(tokens)?.[1]?.trim();
  const pixels = (value: string | undefined) => value?.endsWith('rem') ? Number.parseFloat(value) * 16 : Number.parseFloat(value ?? 'NaN');

  it('matches the definition', async () => {
    const {ORIGINAL} = await import('../src/themes/original');
    expect(pixels(token('radius-md'))).toBe(ORIGINAL.shape.control);
    expect(pixels(token('radius-lg'))).toBe(ORIGINAL.shape.card);
    expect(pixels(token('radius-hero'))).toBe(ORIGINAL.shape.hero);
    expect(Number(token('font-display-weight'))).toBe(ORIGINAL.type.display_weight);
  });
});

// What tokens.css derives differently at night, apply.ts writes for a
// chosen mode, so Light or Dark overrides the device fully (review on #408).
describe('tokens that change with the mode', () => {
  it('are all written when a member chooses Light or Dark', async () => {
    const {MODE_TOKENS} = await import('../src/themes/modeTokens');
    const match = /@media \(prefers-color-scheme: dark\) \{\s*:root:not\(\[data-host="external"\]\) \{([^}]*)\}/.exec(tokens);
    const night = Object.fromEntries([...(match?.[1] ?? '').matchAll(/(--[a-z-]+):\s*([^;]+);/g)].filter(([, name]) => !name?.startsWith('--theme-')).map(([, name, value]) => [name, value?.trim()]));
    expect(Object.keys(night).length).toBeGreaterThan(0);
    expect(MODE_TOKENS.dark).toEqual(night);
    for (const name of Object.keys(night)) {
      const day = new RegExp(`^\\s*${name}:\\s*([^;]+);`, 'm').exec(tokens)?.[1]?.trim();
      expect(MODE_TOKENS.light[name], name).toBe(day);
    }
  });
});

// A theme may round controls fully (ADR 0047 §3), and only controls: a
// panel with a pill's corner is an oval. Controls take `--radius-control`;
// panels and tall fields keep `--radius-md`.
describe('the control corner', () => {
  const primitives = read('src/components/ui/primitives.css');
  const rule = (css: string, selector: string) => new RegExp(`(?:^|[},])\\s*${selector.replace(/[.[\]]/g, '\\$&')}\\s*(?:,[^{]*)?\\{([^}]*)\\}`, 'm').exec(css)?.[1] ?? '';

  it('follows the panel corner until a theme sets it', () => {
    expect(/^\s*--radius-control:\s*([^;]+);/m.exec(tokens)?.[1]?.trim()).toBe('var(--radius-md)');
  });

  it('is what buttons and one-line fields use', () => {
    expect(rule(primitives, '.ui-button')).toContain('border-radius: var(--radius-control)');
    expect(rule(primitives, '.ui-field__control')).toContain('border-radius: var(--radius-control)');
  });

  it('is not what a field of several lines uses', () => {
    expect(rule(primitives, 'textarea.ui-field__control')).toContain('border-radius: var(--radius-md)');
  });

  it('is never what a section, a table or a dialog uses', () => {
    expect(rule(read('src/objects/objects.css'), '.object-section')).toContain('border-radius: var(--radius-md)');
    expect(rule(read('src/objects/objects.css'), '.object-table-wrap')).toContain('border-radius: var(--radius-md)');
    expect(rule(primitives, '.ui-modal__panel')).toContain('border-radius: var(--radius-md)');
  });
});

// Density (ADR 0047 §3) scales padding and row spacing only: every spacing
// step follows one scale a theme sets, and touch targets, control heights
// and text sizes do not.
describe('density', () => {
  const declared = (name: string) => new RegExp(`^\\s*--${name}:\\s*([^;]+);`, 'm').exec(tokens)?.[1]?.trim();

  it('is one scale, 1 until a theme sets it', () => {
    expect(declared('density-scale')).toBe('1');
  });

  it('scales every spacing step', () => {
    for (const step of [1, 2, 3, 4, 5, 6, 8, 10, 12, 16]) {
      expect(declared(`space-${step}`), `space-${step}`).toMatch(/^calc\([0-9.]+rem \* var\(--density-scale\)\)$/);
    }
    expect(declared('space-0')).toBe('0');
  });

  it('never scales a touch target, a control height or text', () => {
    for (const token of ['target-min', 'control-height-sm', 'control-height-md', 'text-xs', 'text-sm', 'text-md']) {
      expect(declared(token) ?? '', token).not.toContain('density');
    }
  });
});

// The top bar, the rail and the page margins keep their spacing at every
// density (decided on #421): they reset the scale, or use fixed values.
describe('density leaves the shell’s frame alone', () => {
  const shell = read('src/shell/app-shell.tsx'.replace('app-shell.tsx', 'AppShell.tsx'));
  const css = read('src/shell/app-shell.css');

  it('resets the scale inside an element marked density-fixed', () => {
    expect(tokens).toMatch(/\.density-fixed\s*\{[^}]*--density-scale:\s*1;/);
    expect(tokens).toMatch(/:root,\s*\.density-fixed\s*\{[^}]*--space-4:/);
  });

  it('marks the top bar, the rail and the phone menu', () => {
    for (const part of ['shell-topbar', 'shell-rail', 'mobile-nav']) {
      expect(shell, part).toMatch(new RegExp(`className=[{"'\`][^>]*\\b${part}\\b[^>]*density-fixed|className=[{"'\`][^>]*density-fixed[^>]*\\b${part}\\b`));
    }
  });

  it('gives the page fixed margins', () => {
    for (const rule of css.match(/\.content-canvas\s*\{[^}]*\}/g) ?? []) expect(rule).not.toMatch(/padding[^;]*var\(--space-/);
  });
});

// The next visit is the hero of Today (ADR 0047 §2): the theme's hero fill,
// text colour and corner, its focus ring in the hero's text colour, and
// Directions as its strongest button.
describe('the hero card', () => {
  const today = read('src/today/today.css');
  const rule = (selector: string) => new RegExp(`(?:^|[},])\\s*${selector.replace(/[.[\]]/g, '\\$&')}\\s*\\{([^}]*)\\}`, 'm').exec(today)?.[1] ?? '';

  it('is drawn in the hero role and corner', () => {
    const next = rule('.today-card--next');
    expect(next).toContain('background: var(--theme-hero)');
    expect(next).toContain('color: var(--theme-on-hero)');
    expect(next).toContain('border-radius: var(--radius-hero)');
    expect(next).toContain('--focus-ring: var(--theme-on-hero)');
    expect(next).toContain('--focus-offset: var(--theme-hero)');
  });

  it('draws the record’s fields in the hero’s text colour too (review on #425)', () => {
    expect(today).toMatch(/\.today-card--next \.today-fields dt[^{]*\{[^}]*color: var\(--theme-on-hero\)/);
    expect(today).toMatch(/\.today-card--next \.today-fields[,\s][^{]*\{[^}]*color: var\(--theme-on-hero\)/);
  });

  it('makes Directions the strongest button', () => {
    const primary = rule('.today-card--next .ui-button--primary');
    expect(primary).toContain('background: var(--theme-on-hero)');
    expect(primary).toContain('color: var(--theme-hero)');
  });
});

// Ornaments (ADR 0047 §4, §5): a band the card is laid out around, never
// under text, coloured by a token the host derives, and off under more
// contrast and forced colours.
describe('the ornament band', () => {
  const today = read('src/today/today.css');

  it('has a colour until a theme sets one: the hero’s text colour', () => {
    expect(/^\s*--hero-ornament:\s*([^;]+);/m.exec(tokens)?.[1]?.trim()).toBe('var(--theme-on-hero)');
  });

  it('is off under more contrast and forced colours, and the card keeps its own padding', () => {
    expect(today).toMatch(/@media \(prefers-contrast: more\), \(forced-colors: active\)\s*\{[^@]*\.hero-ornament\s*\{\s*display: none;/);
    expect(today).toMatch(/@media \(prefers-contrast: more\), \(forced-colors: active\)\s*\{[^@]*\.today-card--ornament\s*\{\s*padding-inline-start:/);
  });
});
