/**
 * Themes as inert, checked data (ADR 0047 §6).
 *
 * The shell reads themes from the contributions and refuses any that fail,
 * with the same reason the registry gives: the Rust validator in
 * `crates/plugin-contract/src/themes.rs` runs the same rules, in the same
 * order, against the same cases (`crates/plugin-contract/fixtures/themes`).
 * Its first failure is reported: the theme's own fields, then each mode's
 * roles (unknown, missing, invalid colour), light then dark, then
 * contrast, light then dark.
 *
 * A theme read from the network is checked for its shape first, as serde
 * does on the server: anything not shaped like a theme is `malformed`.
 */

export const REQUIRED_ROLES = [
  'canvas', 'surface', 'surface_muted', 'text', 'text_muted', 'line', 'line_strong',
  'primary', 'on_primary', 'hero', 'on_hero', 'link',
  'positive', 'positive_text', 'caution', 'caution_text', 'danger', 'danger_text',
  'rail', 'on_rail',
] as const;
export const OPTIONAL_ROLES = ['ornament_1', 'ornament_2'] as const;
export const BUNDLED_FONTS = ['archivo', 'dm_sans', 'figtree', 'fraunces', 'manrope', 'nunito', 'plus_jakarta_sans', 'rubik', 'young_serif'] as const;
export const ORNAMENTS = ['none', 'stripes', 'tiles', 'rings', 'flag', 'petals', 'stitch', 'elephant'] as const;
export const DENSITIES = ['compact', 'comfortable', 'spacious'] as const;
export const MOTIONS = ['none', 'minimal', 'gentle', 'expressive'] as const;

export type Role = typeof REQUIRED_ROLES[number] | typeof OPTIONAL_ROLES[number];
export type ThemeRoles = Partial<Record<Role, string>> & Record<typeof REQUIRED_ROLES[number], string>;
export type Radius = number | 'full';

/** A theme that passed {@link validateTheme}. */
export type Theme = {
  name: string;
  label: string;
  description?: string;
  type: {display: typeof BUNDLED_FONTS[number]; text: typeof BUNDLED_FONTS[number]; display_weight: number; display_width?: number};
  shape: {control: Radius; card: number; hero: number};
  density: typeof DENSITIES[number];
  motion: typeof MOTIONS[number];
  ornament: typeof ORNAMENTS[number];
  light: ThemeRoles;
  dark: ThemeRoles;
};

export const MAX_THEME_NAME = 32;
export const MAX_THEME_LABEL = 32;
export const MAX_THEME_DESCRIPTION = 160;
export const MAX_THEME_RADIUS = 32;

/** Foreground, background and the least contrast between them, in order (ADR 0047 §6). */
export const CONTRAST_PAIRS: readonly [Role, Role, number][] = [
  ['text', 'canvas', 4.5], ['text', 'surface', 4.5], ['text', 'surface_muted', 4.5],
  ['text_muted', 'canvas', 4.5], ['text_muted', 'surface', 4.5],
  ['link', 'canvas', 4.5], ['link', 'surface', 4.5],
  ['on_primary', 'primary', 4.5], ['on_hero', 'hero', 4.5], ['on_rail', 'rail', 4.5],
  ['positive_text', 'surface', 4.5], ['caution_text', 'surface', 4.5], ['danger_text', 'surface', 4.5],
  ['canvas', 'danger', 4.5],
  ['line_strong', 'canvas', 3], ['line_strong', 'surface', 3],
  ['primary', 'canvas', 3], ['primary', 'surface', 3],
];

export type ThemeIssueReason =
  | 'malformed' | 'invalid_name' | 'invalid_text' | 'out_of_range' | 'unknown_font'
  | 'unknown_ornament' | 'missing_role' | 'unknown_role' | 'invalid_colour' | 'contrast';

/** The first thing wrong with a theme; `ratio` for contrast. */
export type ThemeIssue = {reason: ThemeIssueReason; field: string; ratio?: number};

const issue = (reason: ThemeIssueReason, field: string): ThemeIssue => ({reason, field});
const isObject = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
const isInteger = (value: unknown): value is number => typeof value === 'number' && Number.isInteger(value);
const known = <T extends string>(list: readonly T[], value: string): value is T => (list as readonly string[]).includes(value);

/** The shape a theme must have before its values are read: keys and their types. */
function shapeIssue(value: unknown): ThemeIssue | null {
  if (!isObject(value)) return issue('malformed', 'theme');
  const top = ['name', 'label', 'description', 'type', 'shape', 'density', 'motion', 'ornament', 'light', 'dark'];
  const extra = Object.keys(value).find(key => !top.includes(key));
  if (extra !== undefined) return issue('malformed', extra);
  for (const key of ['name', 'label', 'density', 'motion', 'ornament']) if (typeof value[key] !== 'string') return issue('malformed', key);
  if (value.description !== undefined && typeof value.description !== 'string') return issue('malformed', 'description');
  const type = value.type;
  if (!isObject(type)) return issue('malformed', 'type');
  const typeExtra = Object.keys(type).find(key => !['display', 'text', 'display_weight', 'display_width'].includes(key));
  if (typeExtra !== undefined) return issue('malformed', `type.${typeExtra}`);
  for (const key of ['display', 'text']) if (typeof type[key] !== 'string') return issue('malformed', `type.${key}`);
  if (!isInteger(type.display_weight)) return issue('malformed', 'type.display_weight');
  if (type.display_width !== undefined && !isInteger(type.display_width)) return issue('malformed', 'type.display_width');
  const shape = value.shape;
  if (!isObject(shape)) return issue('malformed', 'shape');
  const shapeExtra = Object.keys(shape).find(key => !['control', 'card', 'hero'].includes(key));
  if (shapeExtra !== undefined) return issue('malformed', `shape.${shapeExtra}`);
  for (const key of ['control', 'card', 'hero']) if (!isInteger(shape[key]) && typeof shape[key] !== 'string') return issue('malformed', `shape.${key}`);
  for (const mode of ['light', 'dark']) if (!isObject(value[mode])) return issue('malformed', mode);
  return null;
}

/** `[a-z][a-z0-9_]{0,31}`. */
export const validThemeName = (name: string): boolean => name.length <= MAX_THEME_NAME && /^[a-z][a-z0-9_]*$/.test(name);

// Control and format characters, bidirectional overrides among them.
const hidden = /[\p{Cc}\u200b-\u200f\u202a-\u202e\u2060-\u2069\ufeff]/u;

function textIssue(field: string, text: string, min: number, max: number): ThemeIssue | null {
  const length = [...text].length;
  if (length < min || length > max || (min > 0 && text.trim() === '')) return issue('out_of_range', field);
  if (hidden.test(text)) return issue('invalid_text', field);
  return null;
}

function radiusIssue(field: string, radius: unknown, allowFull: boolean): ThemeIssue | null {
  const fits = isInteger(radius) ? radius >= 0 && radius <= MAX_THEME_RADIUS : allowFull && radius === 'full';
  return fits ? null : issue('out_of_range', field);
}

/** A colour as `#rrggbb`, as red, green and blue from 0 to 255. */
export function parseColour(value: unknown): [number, number, number] | null {
  if (typeof value !== 'string' || !/^#[0-9a-fA-F]{6}$/.test(value)) return null;
  return [1, 3, 5].map(at => parseInt(value.slice(at, at + 2), 16)) as [number, number, number];
}

function luminance([red, green, blue]: [number, number, number]): number {
  const linear = (channel: number) => {
    const value = channel / 255;
    return value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue);
}

/** The WCAG 2.1 contrast ratio between two colours. */
export function contrastRatio(first: [number, number, number], second: [number, number, number]): number {
  const [a, b] = [luminance(first), luminance(second)];
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

function rolesIssue(mode: string, roles: Record<string, unknown>): ThemeIssue | null {
  const unknown = Object.keys(roles).sort().find(role => !known(REQUIRED_ROLES, role) && !known(OPTIONAL_ROLES, role));
  if (unknown !== undefined) return issue('unknown_role', `${mode}.${unknown}`);
  const missing = REQUIRED_ROLES.find(role => !(role in roles));
  if (missing !== undefined) return issue('missing_role', `${mode}.${missing}`);
  for (const role of [...REQUIRED_ROLES, ...OPTIONAL_ROLES]) {
    if (role in roles && parseColour(roles[role]) === null) return issue('invalid_colour', `${mode}.${role}`);
  }
  return null;
}

function contrastIssue(mode: string, roles: Record<string, unknown>): ThemeIssue | null {
  for (const [foreground, background, minimum] of CONTRAST_PAIRS) {
    const field = `${mode}.${foreground}:${background}`;
    const fore = parseColour(roles[foreground]);
    const back = parseColour(roles[background]);
    if (!fore || !back) return issue('missing_role', field);
    const ratio = contrastRatio(fore, back);
    if (ratio < minimum) return {reason: 'contrast', field, ratio};
  }
  return null;
}

/** Checks a theme and returns its first failure, or `null` when it may be used. */
export function validateTheme(value: unknown): ThemeIssue | null {
  const shape = shapeIssue(value);
  if (shape || !isObject(value)) return shape ?? issue('malformed', 'theme');
  const type = value.type as Record<string, unknown>;
  const shapes = value.shape as Record<string, unknown>;
  if (!validThemeName(value.name as string)) return issue('invalid_name', 'name');
  const label = textIssue('label', value.label as string, 1, MAX_THEME_LABEL);
  if (label) return label;
  if (typeof value.description === 'string') {
    const description = textIssue('description', value.description, 0, MAX_THEME_DESCRIPTION);
    if (description) return description;
  }
  for (const key of ['display', 'text'] as const) if (!known(BUNDLED_FONTS, type[key] as string)) return issue('unknown_font', `type.${key}`);
  const weight = type.display_weight as number;
  if (weight < 400 || weight > 900) return issue('out_of_range', 'type.display_weight');
  const width = type.display_width as number | undefined;
  if (width !== undefined && (width < 75 || width > 100)) return issue('out_of_range', 'type.display_width');
  const radius = radiusIssue('shape.control', shapes.control, true) ?? radiusIssue('shape.card', shapes.card, false) ?? radiusIssue('shape.hero', shapes.hero, false);
  if (radius) return radius;
  if (!known(DENSITIES, value.density as string)) return issue('out_of_range', 'density');
  if (!known(MOTIONS, value.motion as string)) return issue('out_of_range', 'motion');
  if (!known(ORNAMENTS, value.ornament as string)) return issue('unknown_ornament', 'ornament');
  const light = value.light as Record<string, unknown>;
  const dark = value.dark as Record<string, unknown>;
  return rolesIssue('light', light) ?? rolesIssue('dark', dark) ?? contrastIssue('light', light) ?? contrastIssue('dark', dark);
}

/** The theme, typed, when it passes; `null` when it does not. */
export function themeFromApi(value: unknown): Theme | null {
  return validateTheme(value) === null ? value as Theme : null;
}
