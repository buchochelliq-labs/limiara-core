import {FONTS} from './fonts';
import {MODE_TOKENS} from './modeTokens';
import {contrastRatio, OPTIONAL_ROLES, parseColour, REQUIRED_ROLES, validateTheme, type Theme, type ThemeRoles} from './validate';

/** Whether the app follows the device's light or dark setting, or keeps to one. */
export type ColourMode = 'system' | 'light' | 'dark';
export const COLOUR_MODES: readonly ColourMode[] = ['system', 'light', 'dark'];

/** The shell's own document; the external host keeps its own schemes (tokens.css). */
const SHELL = ':root:not([data-host="external"])';

const modeDeclarations = (mode: 'light' | 'dark') => Object.entries(MODE_TOKENS[mode]).map(([name, value]) => `${name}: ${value};`);

/** Durations for each motion level, used only where the device allows motion. */
const MOTION: Record<Theme['motion'], [number, number]> = {none: [1, 1], minimal: [80, 120], gentle: [120, 180], expressive: [180, 280]};

const hex = (value: string): string | null => {
  const rgb = parseColour(value);
  return rgb ? `#${rgb.map(channel => channel.toString(16).padStart(2, '0')).join('')}` : null;
};

/** How far an ornament's colour must stand from the hero's to show on it. */
const ORNAMENT_SEPARATION = 1.5;

/**
 * The colour the host draws an ornament in (ADR 0047 §4): the first of the
 * theme's ornament colours that stands apart from its hero, else the hero's
 * text colour. Decoration, never under text, so it needs no more contrast.
 */
function ornamentColour(roles: ThemeRoles): string | null {
  const hero = parseColour(roles.hero);
  for (const value of [roles.ornament_1, roles.ornament_2, roles.on_hero]) {
    const rgb = value === undefined ? null : parseColour(value);
    if (rgb && hero && (value === roles.on_hero || contrastRatio(rgb, hero) >= ORNAMENT_SEPARATION)) return hex(value as string);
  }
  return null;
}

/** A mode's roles as declarations, each colour written from its parsed value. */
function roleDeclarations(roles: ThemeRoles, scheme: 'light' | 'dark' | null): string[] {
  const declarations = scheme ? [`color-scheme: ${scheme};`] : [];
  for (const role of [...REQUIRED_ROLES, ...OPTIONAL_ROLES]) {
    const value = roles[role];
    const colour = value === undefined ? null : hex(value);
    if (colour) declarations.push(`--theme-${role.replace(/_/g, '-')}: ${colour};`);
  }
  const ornament = ornamentColour(roles);
  if (ornament) declarations.push(`--hero-ornament: ${ornament};`);
  return declarations;
}

const block = (declarations: string[]) => `${SHELL} {\n  ${declarations.join('\n  ')}\n}`;
/** How much a density scales spacing (ADR 0047 §3). */
const DENSITY_SCALE = {compact: 0.8, comfortable: 1, spacious: 1.25} as const;
const radius = (value: number | 'full') => value === 'full' ? '999px' : `${Math.round(value)}px`;

/**
 * A theme as a stylesheet (ADR 0047 §7), from typed values only: a theme
 * that fails the validator gives none, and nothing it says is copied as
 * text. Original following the device gives none either, because
 * tokens.css holds it. Motion sits under `prefers-reduced-motion:
 * no-preference`, so reduced motion always wins.
 */
export function themeStylesheet(theme: Theme, mode: ColourMode, {builtIn}: {builtIn: boolean}): string {
  if (validateTheme(theme) !== null) return '';
  if (builtIn && mode === 'system') return '';
  const shared = [
    `--font-sans: ${FONTS[theme.type.text].stack};`,
    `--font-display: ${FONTS[theme.type.display].stack};`,
    `--font-display-weight: ${Math.round(theme.type.display_weight)};`,
    `--font-display-stretch: ${Math.round(theme.type.display_width ?? 100)}%;`,
    `--radius-control: ${radius(theme.shape.control)};`,
    // Panels share the control's corner unless controls are pills: a tall
    // panel with a pill's corner is an oval, so it takes the card's.
    `--radius-md: ${radius(theme.shape.control === 'full' ? theme.shape.card : theme.shape.control)};`,
    `--radius-lg: ${radius(theme.shape.card)};`,
    `--radius-hero: ${radius(theme.shape.hero)};`,
    `--density-scale: ${DENSITY_SCALE[theme.density]};`,
  ];
  const [fast, standard] = MOTION[theme.motion];
  const sheets = [];
  if (mode === 'system') {
    sheets.push(block([...shared, ...roleDeclarations(theme.light, null), ...modeDeclarations('light')]));
    sheets.push(`@media (prefers-color-scheme: dark) {\n${block([...roleDeclarations(theme.dark, null), ...modeDeclarations('dark')])}\n}`);
  } else {
    sheets.push(block([...shared, ...roleDeclarations(mode === 'dark' ? theme.dark : theme.light, mode), ...modeDeclarations(mode)]));
  }
  sheets.push(`@media (prefers-reduced-motion: no-preference) {\n${block([`--motion-fast: ${fast}ms;`, `--motion-standard: ${standard}ms;`])}\n}`);
  return sheets.join('\n');
}

const SHEET_ATTRIBUTE = 'data-limiara-theme';

/**
 * Applies a theme to the shell's document, or removes the one applied
 * when there is nothing to add. Its families load on demand.
 */
export function applyTheme(choice: {theme: Theme; builtIn: boolean} | null, mode: ColourMode): void {
  if (typeof document === 'undefined') return;
  const css = choice ? themeStylesheet(choice.theme, mode, {builtIn: choice.builtIn}) : '';
  let element = document.querySelector<HTMLStyleElement>(`style[${SHEET_ATTRIBUTE}]`);
  if (!css) {
    element?.remove();
    return;
  }
  if (!element) {
    element = document.createElement('style');
    element.setAttribute(SHEET_ATTRIBUTE, '');
    document.head.append(element);
  }
  element.textContent = css;
  if (choice) for (const font of new Set([choice.theme.type.display, choice.theme.type.text])) void FONTS[font].load().catch(() => undefined);
}
