// @vitest-environment happy-dom
// The resolved form holds words, so a language switch resolves it again.
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, expect, it} from 'vitest';
import {LanguageProvider, loadMessages, useLanguage} from '../i18n';
import {createFixtureContactsClient} from './fixture-client';
import {PersonForm} from './PersonForm';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  window.localStorage.clear();
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  window.localStorage.clear();
});

function Switch() {
  const {setChoice} = useLanguage();
  return <button id="switch" onClick={() => setChoice('pt-PT')}>pt</button>;
}

it('says the choices of the form in the new language after a switch, with the form still open', async () => {
  await loadMessages('pt-PT');
  const client = createFixtureContactsClient();
  const options = () => [...container.querySelectorAll('option')].map(option => option.textContent);
  const settle = () => act(async () => { for (let i = 0; i < 5; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
  await act(async () => root.render(<LanguageProvider preferred={['en-GB']}><Switch /><PersonForm client={client} onNavigate={() => undefined} /></LanguageProvider>));
  await settle();
  const form = container.querySelector('form');
  expect(options()).toContain('No organisation');
  await act(async () => { container.querySelector<HTMLButtonElement>('#switch')?.click(); });
  await settle();
  expect(container.querySelector('form')).toBe(form);
  expect(options()).not.toContain('No organisation');
  expect(options()).toContain('Sem organização');
});
