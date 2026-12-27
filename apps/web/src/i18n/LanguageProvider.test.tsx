// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {availableLanguages, LanguageProvider, loadMessages, prepareLanguage, selectableLanguages, sourceText, useLanguage, useT} from './LanguageProvider';
import type {CompiledMessages} from 'virtual:limiara-locales';
import {formatLocale} from './format';
import {requestLanguage} from './request';
import {LANGUAGE_CHOICE_KEY} from './storage';
import {LanguageSettingsPage} from '../shell/LanguageSettings';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  localStorage.clear();
  document.documentElement.removeAttribute('lang');
  document.documentElement.removeAttribute('dir');
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  localStorage.clear();
});

/** Waits until the chosen language's chunk has loaded and rendered; the first load compiles it. */
async function settle(done: () => boolean = () => false) {
  for (let index = 0; index < 400 && !done(); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
}

function Probe() {
  const t = useT();
  const {language, setChoice} = useLanguage();
  return <div>
    <p id="home">{t('shell.nav.home')}</p>
    <p id="language">{language}</p>
    <button id="pt" onClick={() => setChoice('pt-PT')}>pt</button>
    <button id="system" onClick={() => setChoice(null)}>system</button>
    <button id="rtl" onClick={() => setChoice('ar-XB')}>rtl</button>
  </div>;
}

const text = (selector: string) => container.querySelector(selector)?.textContent;
const click = (selector: string) => act(() => { container.querySelector<HTMLElement>(selector)?.click(); });

describe('the shell’s language (ADR 0042 §1, §2)', () => {
  it('offers English and Portuguese, and the pseudo-locales in test builds', () => {
    expect(availableLanguages).toEqual(expect.arrayContaining(['en', 'pt', 'pt-PT', 'en-XA', 'ar-XB']));
    expect(selectableLanguages.slice(0, 2)).toEqual(['en', 'pt-PT']);
  });

  it('follows the browser’s languages, and sets lang and dir', async () => {
    await act(async () => root.render(<LanguageProvider preferred={['pt-PT', 'en']}><Probe /></LanguageProvider>));
    await settle(() => text('#home') === 'Início');
    expect(text('#home')).toBe('Início');
    expect(document.documentElement.lang).toBe('pt-PT');
    expect(document.documentElement.dir).toBe('ltr');
    expect(formatLocale()).toBe('pt-PT');
  });

  it('applies the member’s choice at once, without a reload, and remembers it per browser', async () => {
    await act(async () => root.render(<LanguageProvider preferred={['en-GB']}><Probe /></LanguageProvider>));
    expect(text('#home')).toBe('Home');
    expect(document.documentElement.lang).toBe('en');
    await click('#pt');
    await settle(() => text('#home') === 'Início');
    expect(text('#home')).toBe('Início');
    expect(document.documentElement.lang).toBe('pt-PT');
    expect(localStorage.getItem(LANGUAGE_CHOICE_KEY)).toBe('pt-PT');
    // English read in Britain formats for Britain; Portuguese chosen there formats as pt-GB.
    expect(formatLocale()).toBe('pt-GB');
    await click('#system');
    await settle(() => text('#home') === 'Home');
    expect(text('#home')).toBe('Home');
    expect(localStorage.getItem(LANGUAGE_CHOICE_KEY)).toBeNull();
  });

  it('starts in a stored choice, resolved before the first render', async () => {
    localStorage.setItem(LANGUAGE_CHOICE_KEY, 'pt-PT');
    const initial = await prepareLanguage();
    expect(initial.language).toBe('pt-PT');
    await act(async () => root.render(<LanguageProvider initial={initial} preferred={['en']}><Probe /></LanguageProvider>));
    expect(text('#home')).toBe('Início');
  });

  it('ignores a stored choice that is not shipped', async () => {
    localStorage.setItem(LANGUAGE_CHOICE_KEY, 'fr');
    await act(async () => root.render(<LanguageProvider preferred={['en']}><Probe /></LanguageProvider>));
    await settle(() => true);
    expect(text('#language')).toBe('en');
  });

  it('asks for labels in the language it shows, once it shows it', async () => {
    await act(async () => root.render(<LanguageProvider preferred={['en']}><Probe /></LanguageProvider>));
    expect(requestLanguage()).toBe('en');
    await click('#pt');
    await settle(() => text('#language') === 'pt-PT');
    expect(requestLanguage()).toBe('pt-PT');
    await click('#system');
    await settle(() => text('#language') === 'en');
    expect(requestLanguage()).toBe('en');
  });

  it('lays a right-to-left language out right to left', async () => {
    await act(async () => root.render(<LanguageProvider preferred={['en']}><Probe /></LanguageProvider>));
    await click('#rtl');
    await settle(() => document.documentElement.lang === 'ar-XB');
    expect(document.documentElement.lang).toBe('ar-XB');
    expect(document.documentElement.dir).toBe('rtl');
    expect(text('#home')).not.toBe('Home');
  });
});

const choose = async (select: HTMLSelectElement, value: string) => {
  await act(async () => { select.value = value; select.dispatchEvent(new Event('change', {bubbles: true})); });
};

describe('Settings → Language (ADR 0042 §2)', () => {
  it('lists the system language with what it gives, then each language in its own name, in one list, and applies a choice at once', async () => {
    await act(async () => root.render(<LanguageProvider preferred={['en-GB']}><LanguageSettingsPage onNavigate={() => undefined} /></LanguageProvider>));
    const select = () => container.querySelector('select') as HTMLSelectElement;
    const labels = () => [...select().options].map(option => option.textContent?.replace(/[\u2068\u2069]/g, ''));
    expect(container.querySelector(`label[for="${CSS.escape(select().id)}"]`)?.textContent).toBe('Language');
    expect(container.querySelector('input[type="radio"]')).toBeNull();
    expect(labels().slice(0, 3)).toEqual(['System language (currently English)', 'English', 'Português (Portugal) (preview)']);
    expect(select().value).toBe('');
    // pt-PT is a preview (ADR 0042 §10), marked in the page's language.
    expect([...select().options].find(option => option.value === 'pt-PT')?.textContent).toContain('(preview)');
    await choose(select(), 'pt-PT');
    await settle(() => container.querySelector('h1')?.textContent === 'Idioma');
    expect(container.querySelector('h1')?.textContent).toBe('Idioma');
    expect(labels()[0]).toBe('Idioma do sistema (atualmente English)');
    expect(select().value).toBe('pt-PT');
    expect(document.documentElement.lang).toBe('pt-PT');
  });
});

describe('Settings → Language while a language loads (ADR 0042 §2)', () => {
  it('says a language is loading, says when it could not be loaded, and tries again', async () => {
    let fail = true;
    let release: () => void = () => undefined;
    const load = vi.fn((tag: string) => fail
      ? Promise.reject(new Error('Failed to fetch dynamically imported module'))
      : new Promise<CompiledMessages>(resolve => { release = () => resolve(loadMessages(tag)); }));
    await act(async () => root.render(<LanguageProvider preferred={['en-GB']} loadLanguage={load}><LanguageSettingsPage onNavigate={() => undefined} /></LanguageProvider>));
    await choose(container.querySelector('select') as HTMLSelectElement, 'pt-PT');
    await settle(() => Boolean(container.querySelector('[role="alert"]')));
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('The language could not be loaded');
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('so the app is still shown in');
    expect(container.querySelector('h1')?.textContent).toBe('Language');
    expect(document.documentElement.lang).toBe('en');

    fail = false;
    const retry = [...container.querySelectorAll('button')].find(button => button.textContent === 'Try again');
    expect(retry).toBeDefined();
    await act(async () => { retry?.click(); });
    expect(container.querySelector('[role="alert"]')).toBeNull();
    expect(container.querySelector('.language-settings__loading')?.textContent).toMatch(/^Loading .*Português \(Portugal\).*…$/);
    expect(load).toHaveBeenCalledTimes(2);
    await act(async () => { release(); });
    await settle(() => container.querySelector('h1')?.textContent === 'Idioma');
    expect(container.querySelector('h1')?.textContent).toBe('Idioma');
    expect(container.querySelector('.language-settings__loading')).toBeNull();
  });
});

describe('arguments inside messages (ADR 0042 §9)', () => {
  it('isolates string arguments, so their direction cannot reorder the sentence', () => {
    expect(sourceText('devices.revoke.denied', {name: 'Ada\u202Eenohp'})).toBe('You cannot revoke \u2068Ada\u202Eenohp\u2069.');
    expect(sourceText('shell.announce.workspace_loaded', {workspace: 'Engines', count: 2})).toBe('\u2068Engines\u2069 loaded. 2 features available.');
  });

  it('leaves numbers and closed select values alone', () => {
    expect(sourceText('shell.home.greeting', {part: 'morning', name: 'Ada'})).toBe('Good morning, \u2068Ada\u2069');
    expect(sourceText('search.showing_first', {count: 1000})).toBe('Showing the first 1,000. Add words to narrow the search.');
  });

  function Spoofed() {
    const t = useT();
    return <button id="spoofed" aria-label={t.accessibleName('devices.revoke.named', {name: 'Ada\u202Eenoh\u2066p\u2069'})}>x</button>;
  }

  it('keeps an accessible name as people say it, without an override that could reorder it', async () => {
    function Named() {
      const t = useT();
      return <div>
        <label id="name" htmlFor="field" className="sr-only">{t.accessibleName('members.reports_to_label', {member: 'Riley Rep'})}</label>
        <select id="field" />
        <button id="shown" aria-label={t.accessibleName('devices.revoke.named', {name: 'Ada'})} title={t('devices.revoke.named', {name: 'Ada'})}>x</button>
      </div>;
    }
    await act(async () => root.render(<LanguageProvider preferred={['en']}><Named /></LanguageProvider>));
    expect(text('#name')).toBe('Riley Rep reports to');
    expect(container.querySelector('#shown')?.getAttribute('aria-label')).toBe('Revoke Ada');
    // A tooltip is drawn, so it keeps the isolates.
    expect(container.querySelector('#shown')?.getAttribute('title')).toBe('Revoke \u2068Ada\u2069');
    // An override or isolate in a name is dropped, so it cannot reorder the name where assistive technology draws it.
    await act(async () => root.render(<LanguageProvider preferred={['en']}><Spoofed /></LanguageProvider>));
    expect(container.querySelector('#spoofed')?.getAttribute('aria-label')).toBe('Revoke Adaenohp');
  });

  it('isolates string arguments of rich messages too', async () => {
    function Rich() {
      const t = useT();
      return <p id="rich">{t.rich('devices.revoke.denied', {name: 'Ada\u202Eenohp'})}</p>;
    }
    await act(async () => root.render(<LanguageProvider preferred={['en']}><Rich /></LanguageProvider>));
    expect(container.querySelector('#rich')?.textContent).toBe('You cannot revoke \u2068Ada\u202Eenohp\u2069.');
  });
});
