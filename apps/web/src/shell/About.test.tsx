// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {AboutPage} from './About';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

/** The page's text without the marks that isolate a name's direction. */
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]/g, '');

async function open(language: string, until: string) {
  await act(async () => root.render(<LanguageProvider preferred={[language]}><AboutPage onNavigate={() => undefined} /></LanguageProvider>));
  // The language's messages load on their own.
  for (let index = 0; index < 400 && !plain(container.textContent).includes(until); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
}

describe('About', () => {
  it('tells the story, with love as a purple heart that is named for screen readers', async () => {
    await open('en-GB', 'About Limiara');
    expect(plain(container.querySelector('h1')?.textContent)).toBe('About Limiara');
    const text = plain(container.textContent);
    expect(text).toContain('Limiara was made after a short visit to Portugal');
    expect(text).toContain('built for small teams');
    expect(text).toContain('Development started in July 2026');
    expect(text).toContain('Made by Buchochelliq Labs.');
    expect(text).not.toMatch(/\blove\b/);
    const hearts = [...container.querySelectorAll('[role="img"].about__heart')];
    expect(hearts).toHaveLength(1);
    for (const heart of hearts) {
      expect(heart.textContent).toBe('💜');
      expect(heart.getAttribute('aria-label')).toBe('love');
    }
    expect(plain(container.querySelector('.about__tagline')?.textContent)).toBe('Made with 💜 for my Tio.');
    expect(container.querySelector('img.about__mark')?.getAttribute('alt')).toContain('light bulb');
    expect(container.querySelectorAll('h2')).toHaveLength(2);
    // The tio is named once, at the end.
    expect(text.match(/\btio\b/gi)).toHaveLength(1);
  });

  it('reads in European Portuguese, keeping the heart and the Tio', async () => {
    await open('pt-PT', 'Acerca do Limiara');
    const text = plain(container.textContent);
    expect(plain(container.querySelector('h1')?.textContent)).toBe('Acerca do Limiara');
    expect(text).toContain('julho de 2026');
    expect(plain(container.querySelector('.about__tagline')?.textContent)).toBe('Feito com 💜 para o meu Tio.');
    expect(container.querySelector('.about__heart')?.getAttribute('aria-label')).toBe('amor');
  });
});
