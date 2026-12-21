// @vitest-environment happy-dom
import {renderToStaticMarkup} from 'react-dom/server';
import {describe, expect, it} from 'vitest';
import {ORNAMENTS} from './validate';
import {HeroOrnament} from './ornaments';

// The host draws each ornament (ADR 0047 §4) as decoration only: a band of
// pattern, hidden from assistive technology, with no text in it.
describe('the ornaments', () => {
  it('draws nothing for none', () => {
    expect(renderToStaticMarkup(<HeroOrnament name="none" />)).toBe('');
  });

  it('draws every other ornament as one hidden band of pattern', () => {
    for (const name of ORNAMENTS.filter(candidate => candidate !== 'none')) {
      const html = renderToStaticMarkup(<HeroOrnament name={name} />);
      const host = document.createElement('div');
      host.innerHTML = html;
      const svg = host.querySelector('svg');
      expect(host.querySelectorAll('svg'), name).toHaveLength(1);
      expect(svg?.getAttribute('aria-hidden'), name).toBe('true');
      expect(svg?.getAttribute('focusable'), name).toBe('false');
      expect(svg?.getAttribute('class'), name).toBe(`hero-ornament hero-ornament--${name}`);
      expect(host.textContent, name).toBe('');
    }
  });

  it('gives each band its own pattern, so two on a page never share one', () => {
    const html = renderToStaticMarkup(<><HeroOrnament name="stripes" /><HeroOrnament name="stripes" /></>);
    const ids = [...html.matchAll(/<pattern id="([^"]+)"/g)].map(match => match[1]);
    expect(ids).toHaveLength(2);
    expect(new Set(ids).size).toBe(2);
  });
});
