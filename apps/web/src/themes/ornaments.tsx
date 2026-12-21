import {useId} from 'react';
import type {Theme} from './validate';

/**
 * The ornaments the host draws (ADR 0047 §4): a band down the leading edge
 * of the emphasised card, which the card is laid out around so that no
 * text sits on it. Each is decoration only: hidden from assistive
 * technology, with no text, in the colour the theme stylesheet derives
 * (`--hero-ornament`); the flag keeps its own two colours. A theme picks
 * one by name and never supplies a drawing.
 */
export function HeroOrnament({name}: {name: Theme['ornament']}) {
  const id = useId().replace(/[^a-zA-Z0-9_-]/g, '');
  if (name === 'none') return null;
  const pattern = `hero-ornament-${id}`;
  const tile = (width: number, height: number, body: React.ReactNode, transform?: string) => <>
    <defs><pattern id={pattern} width={width} height={height} patternUnits="userSpaceOnUse" patternTransform={transform}>{body}</pattern></defs>
    <rect width="100%" height="100%" fill={`url(#${pattern})`} />
  </>;
  const drawings: Record<Exclude<Theme['ornament'], 'none'>, React.ReactNode> = {
    // Hazard stripes.
    stripes: tile(12, 12, <rect width="6" height="12" fill="currentColor" />, 'rotate(45)'),
    // Azulejo: a ring in a square, quartered.
    tiles: tile(24, 24, <g fill="none" stroke="currentColor" strokeWidth="1.5"><rect x="1" y="1" width="22" height="22" /><circle cx="12" cy="12" r="6" /><path d="M12 2v20M2 12h20" /></g>),
    // Concentric rings.
    rings: tile(24, 24, <g fill="none" stroke="currentColor" strokeWidth="1.5"><circle cx="12" cy="12" r="9" /><circle cx="12" cy="12" r="4.5" /></g>),
    // A six-petal flower.
    petals: tile(24, 28, <g fill="currentColor">{[0, 60, 120, 180, 240, 300].map(angle => <ellipse key={angle} cx="12" cy="8" rx="3" ry="5.5" transform={`rotate(${angle} 12 14)`} opacity=".6" />)}<circle cx="12" cy="14" r="2.5" /></g>),
    // Cross-stitch.
    stitch: tile(24, 12, <path d="M2 3l5 6 5-6 5 6 5-6" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />),
    // The elephant from the Limiara mark, one after another.
    elephant: tile(24, 26, <g fill="currentColor" transform="translate(2.5 6) scale(.75) translate(-18 -22)"><ellipse cx="33.2" cy="31.6" rx="6.4" ry="4.6" /><rect x="28.2" y="34" width="2.4" height="5.2" rx="1" /><rect x="31.4" y="34.6" width="2.4" height="4.6" rx="1" /><rect x="34.8" y="34.6" width="2.4" height="4.6" rx="1" /><rect x="37.6" y="34" width="2.4" height="5.2" rx="1" /><circle cx="26.3" cy="29.4" r="3.9" /><path d="M23.2 30.3c-1.9 1.2-2.6 3.4-1.6 5.4.5 1 1.6 1.5 2.5 1.1" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" /></g>),
    // The flag's green band, with the armillary sphere in gold near its top.
    flag: <>
      <rect width="100%" height="100%" style={{fill: 'var(--theme-ornament-1, var(--hero-ornament))'}} />
      <g transform="translate(0 14)" fill="none" strokeWidth="1.6" style={{stroke: 'var(--theme-ornament-2, var(--theme-on-hero))'}}><circle cx="12" cy="12" r="8.5" /><ellipse cx="12" cy="12" rx="8.5" ry="3.4" /><ellipse cx="12" cy="12" rx="3.4" ry="8.5" /><path d="M3.5 12h17" /></g>
    </>,
  };
  return <svg className={`hero-ornament hero-ornament--${name}`} aria-hidden="true" focusable="false">{drawings[name]}</svg>;
}
