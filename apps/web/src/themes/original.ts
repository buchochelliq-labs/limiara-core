import type {Theme} from './validate';

/**
 * Original, the theme the host builds in (ADR 0047 §10): the default
 * wherever no other is chosen. tokens.css holds the same colours, and
 * checks/theme.test.ts keeps both equal to fixtures/themes/original.json.
 */
export const ORIGINAL_ID = 'original';

export const ORIGINAL: Theme = {
  name: 'original',
  label: 'Original',
  description: "From the Limiara mark: the forest-green tile, the warm glow of the bulb and the violet elephant.",
  type: {display: 'plus_jakarta_sans', text: 'plus_jakarta_sans', display_weight: 800},
  shape: {control: 12, card: 16, hero: 22},
  density: 'comfortable',
  motion: 'gentle',
  ornament: 'elephant',
  light: {
    canvas: '#ffffff',
    surface: '#f6f8f6',
    surface_muted: '#e4ece7',
    text: '#0f1f19',
    text_muted: '#4b5b54',
    line: '#d6e0da',
    line_strong: '#6e7f77',
    primary: '#0b4f3a',
    on_primary: '#ffffff',
    hero: '#0b4f3a',
    on_hero: '#fff6dc',
    link: '#5b3fb0',
    positive: '#1a7a4f',
    positive_text: '#136641',
    caution: '#c98a1a',
    caution_text: '#7a5200',
    danger: '#b42318',
    danger_text: '#9b1c14',
    rail: '#0b4f3a',
    on_rail: '#ffffff',
  },
  dark: {
    canvas: '#0b1612',
    surface: '#12211b',
    surface_muted: '#1b2e26',
    text: '#eef5f1',
    text_muted: '#a7bab1',
    line: '#26392f',
    line_strong: '#6f8679',
    primary: '#f8e3b8',
    on_primary: '#0b1612',
    hero: '#0b4f3a',
    on_hero: '#fff6dc',
    link: '#b8a4f0',
    positive: '#4fd39a',
    positive_text: '#79e0b3',
    caution: '#f8c46b',
    caution_text: '#f9d28e',
    danger: '#ff8a80',
    danger_text: '#ffb4ab',
    rail: '#06100c',
    on_rail: '#ffffff',
  },
};
