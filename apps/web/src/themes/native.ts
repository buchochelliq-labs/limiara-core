import type {ColourMode} from './apply';
import {parseColour, type Theme, type ThemeRoles} from './validate';

/** Where the device shell takes the member's appearance for its native parts. */
export const nativeAppearancePath = '/api/device/appearance';

type ChromeColours = {canvas: string; primary: string};

/** What the native parts draw with (ADR 0047 §7): the mode, and four colours. */
export type NativeAppearance = {mode: ColourMode; light: ChromeColours; dark: ChromeColours};

const hex = (value: string): string => {
  const rgb = parseColour(value) ?? [0, 0, 0];
  return `#${rgb.map(channel => channel.toString(16).padStart(2, '0')).join('')}`;
};
const colours = (roles: ThemeRoles): ChromeColours => ({canvas: hex(roles.canvas), primary: hex(roles.primary)});

/** The theme's canvas and primary by day and at night, as `#rrggbb`. */
export const nativeAppearance = (theme: Theme, mode: ColourMode): NativeAppearance => ({mode, light: colours(theme.light), dark: colours(theme.dark)});

/**
 * Sends the appearance to the device shell, so the window behind the page,
 * the light or dark style and system sheets follow the theme. It sends only
 * a change, and a send that failed is tried again with the next one.
 */
export function createNativeChrome(fetcher: typeof fetch = (...args) => fetch(...args)): (theme: Theme, mode: ColourMode) => void {
  let last: string | null = null;
  return (theme, mode) => {
    const body = JSON.stringify(nativeAppearance(theme, mode));
    if (body === last) return;
    last = body;
    const failed = () => { if (last === body) last = null; };
    void fetcher(nativeAppearancePath, {method: 'PUT', credentials: 'same-origin', headers: {'content-type': 'application/json'}, body})
      .then(response => { if (!response.ok) failed(); }, failed);
  };
}
