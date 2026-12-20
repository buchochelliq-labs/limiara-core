import type {BUNDLED_FONTS} from './validate';

export type FontId = typeof BUNDLED_FONTS[number];

const fallback = 'ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif';
const serifFallback = 'Georgia, "Times New Roman", serif';

/**
 * The type families the app bundles (ADR 0047 §3), served from its own
 * origin. Each loads only when a theme uses it: the import is a chunk of
 * the build, never a URL a theme gives. Plus Jakarta Sans, Original's,
 * loads with the app.
 */
export const FONTS: Record<FontId, {stack: string; load: () => Promise<unknown>}> = {
  archivo: {stack: `"Archivo Variable", ${fallback}`, load: () => import('@fontsource-variable/archivo/standard.css')},
  dm_sans: {stack: `"DM Sans Variable", ${fallback}`, load: () => import('@fontsource-variable/dm-sans/wght.css')},
  figtree: {stack: `"Figtree Variable", ${fallback}`, load: () => import('@fontsource-variable/figtree/wght.css')},
  fraunces: {stack: `"Fraunces Variable", ${serifFallback}`, load: () => import('@fontsource-variable/fraunces/wght.css')},
  manrope: {stack: `"Manrope Variable", ${fallback}`, load: () => import('@fontsource-variable/manrope/wght.css')},
  nunito: {stack: `"Nunito Variable", ${fallback}`, load: () => import('@fontsource-variable/nunito/wght.css')},
  plus_jakarta_sans: {stack: `"Plus Jakarta Sans Variable", ${fallback}`, load: () => Promise.resolve()},
  rubik: {stack: `"Rubik Variable", ${fallback}`, load: () => import('@fontsource-variable/rubik/wght.css')},
  young_serif: {stack: `"Young Serif", ${serifFallback}`, load: () => import('@fontsource/young-serif/index.css')},
};
