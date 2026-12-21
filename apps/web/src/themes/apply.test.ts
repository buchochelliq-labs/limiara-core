// @vitest-environment happy-dom
import {afterEach, describe, expect, it} from 'vitest';
import {applyTheme, themeStylesheet} from './apply';
import {ORIGINAL} from './original';
import type {Theme} from './validate';

// A plugin theme, as the contributions carry it once checked (ADR 0047 §7).
const tuga: Theme = {
  ...ORIGINAL,
  name: 'tuga',
  label: 'Tuga',
  type: {display: 'rubik', text: 'rubik', display_weight: 800},
  shape: {control: 'full', card: 14, hero: 20},
  motion: 'expressive',
  light: {...ORIGINAL.light, canvas: '#FFFFFF', primary: '#006b3c'},
};

const shell = ':root:not([data-host="external"])';

describe('a theme as a stylesheet', () => {
  it('adds nothing for Original when it follows the device: tokens.css already holds it', () => {
    expect(themeStylesheet(ORIGINAL, 'system', {builtIn: true})).toBe('');
  });

  it('writes a plugin theme by day, and at night when the device is dark', () => {
    const css = themeStylesheet(tuga, 'system', {builtIn: false});
    expect(css.startsWith(`${shell} {`)).toBe(true);
    expect(css).toContain('--theme-primary: #006b3c;');
    expect(css).toMatch(/@media \(prefers-color-scheme: dark\) \{\s*:root:not\(\[data-host="external"\]\) \{[^}]*--theme-primary: #f8e3b8;/);
    expect(css).toContain('--font-sans: "Rubik Variable"');
    expect(css).toContain('--font-display-weight: 800;');
    expect(css).toContain('--radius-lg: 14px;');
  });

  it('writes the density as one scale on spacing, never on targets or text (ADR 0047 §3)', () => {
    const scale = (density: Theme['density']) => /--density-scale: ([^;]+);/.exec(themeStylesheet({...tuga, density}, 'system', {builtIn: false}))?.[1];
    expect(scale('compact')).toBe('0.8');
    expect(scale('comfortable')).toBe('1');
    expect(scale('spacious')).toBe('1.25');
    const css = themeStylesheet({...tuga, density: 'compact'}, 'system', {builtIn: false});
    expect(css).not.toMatch(/--(target-min|control-height-[a-z]+|text-[a-z0-9]+):/);
  });

  it('picks the ornament’s colour: the first that stands apart from the hero, else the hero’s text colour (ADR 0047 §4)', () => {
    const colour = (light: Partial<Theme['light']>) => /--hero-ornament: (#[0-9a-f]{6});/.exec(themeStylesheet({...tuga, light: {...tuga.light, hero: '#1d4ed8', on_hero: '#ffffff', ...light}}, 'light', {builtIn: false}))?.[1];
    expect(colour({ornament_1: '#f5b800'})).toBe('#f5b800');
    // The same as the hero, so it would not show: the second one.
    expect(colour({ornament_1: '#1d4ed8', ornament_2: '#f5b800'})).toBe('#f5b800');
    expect(colour({ornament_1: '#1d4ed8'})).toBe('#ffffff');
    expect(colour({})).toBe('#ffffff');
  });

  it('rounds only controls fully: a panel that shares their corner takes the card’s', () => {
    // Tuga here has fully rounded controls and 14px cards.
    const css = themeStylesheet(tuga, 'system', {builtIn: false});
    expect(css).toContain('--radius-control: 999px;');
    expect(css).toContain('--radius-md: 14px;');
    expect(css).not.toContain('--radius-md: 999px;');
    // A measured control corner is the panels' corner too, as before.
    const square = themeStylesheet({...tuga, shape: {...tuga.shape, control: 6}}, 'system', {builtIn: false});
    expect(square).toContain('--radius-control: 6px;');
    expect(square).toContain('--radius-md: 6px;');
  });

  it('writes colours from parsed values, never the text it was given', () => {
    const css = themeStylesheet(tuga, 'system', {builtIn: false});
    expect(css).toContain('--theme-canvas: #ffffff;');
    expect(css).not.toContain('#FFFFFF');
  });

  it('keeps to one mode when the member chooses one', () => {
    const dark = themeStylesheet(tuga, 'dark', {builtIn: false});
    expect(dark).toContain('color-scheme: dark;');
    expect(dark).toContain('--theme-primary: #f8e3b8;');
    expect(dark).not.toContain('#006b3c');
    expect(dark).not.toContain('prefers-color-scheme');
    const light = themeStylesheet(ORIGINAL, 'light', {builtIn: true});
    expect(light).toContain('color-scheme: light;');
    expect(light).toContain('--theme-primary: #0b4f3a;');
  });

  // A chosen mode overrides the device fully, the tokens tokens.css derives
  // differently at night included (review on #408).
  it("writes the mode's own derived tokens when the member chooses one", () => {
    const light = themeStylesheet(ORIGINAL, 'light', {builtIn: true});
    expect(light).toContain('--rail-indicator: var(--theme-on-hero);');
    expect(light).toContain('--shadow-overlay: 0 12px 32px rgb(0 0 0 / 18%);');
    const dark = themeStylesheet(ORIGINAL, 'dark', {builtIn: true});
    expect(dark).toContain('--rail-indicator: var(--theme-primary);');
    expect(dark).toContain('--shadow-overlay: 0 12px 32px rgb(0 0 0 / 50%);');
  });

  it('lets reduced motion win over the theme', () => {
    const css = themeStylesheet(tuga, 'system', {builtIn: false});
    expect(css).toMatch(/@media \(prefers-reduced-motion: no-preference\) \{\s*:root:not\(\[data-host="external"\]\) \{[^}]*--motion-standard: \d+ms;/);
    expect(css.replace(/@media \(prefers-reduced-motion: no-preference\)[\s\S]*?\}\s*\}/, '')).not.toContain('--motion-');
  });

  it('refuses a theme that does not pass the validator', () => {
    const faint = {...tuga, light: {...tuga.light, line_strong: '#bac1c7'}};
    expect(themeStylesheet(faint, 'system', {builtIn: false})).toBe('');
  });
});

describe('applying a theme', () => {
  afterEach(() => applyTheme(null, 'system'));

  it('puts the stylesheet in the document, and takes it out again', () => {
    applyTheme({theme: tuga, builtIn: false}, 'system');
    const sheet = document.querySelector('style[data-limiara-theme]');
    expect(sheet?.textContent).toContain('--theme-primary: #006b3c;');
    applyTheme(null, 'system');
    expect(document.querySelector('style[data-limiara-theme]')).toBeNull();
  });
});
