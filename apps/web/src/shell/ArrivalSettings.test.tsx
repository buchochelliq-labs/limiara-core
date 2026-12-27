// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {ArrivalError, arrivalUnavailable, type ArrivalClient, type ArrivalState} from '../device/arrival';
import {ArrivalContext} from '../device/arrivalContext';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {ArrivalSettingsPage} from './ArrivalSettings';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const off: ArrivalState = {available: true, offered: true, enabled: false, radiusM: 150, radiusMinM: 50, radiusMaxM: 500, language: null, location: 'not_determined', notifications: null, watched: 0};
const on: ArrivalState = {...off, enabled: true, location: 'always', notifications: true, watched: 2};

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  localStorage.clear();
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function phone(state: ArrivalState, change?: ArrivalClient['change']): ArrivalClient {
  return {
    state: vi.fn(async () => state),
    change: vi.fn(change ?? (async next => ({...state, enabled: next.enabled ?? state.enabled, radiusM: next.radiusM ?? state.radiusM}))),
    nextPrompt: vi.fn(async () => null),
  };
}

async function open(client: ArrivalClient | null, preferred = ['en-GB']) {
  await act(async () => root.render(<LanguageProvider preferred={preferred}>
    <ArrivalContext.Provider value={client}><ArrivalSettingsPage onNavigate={() => undefined} /></ArrivalContext.Provider>
  </LanguageProvider>));
  await act(async () => { await Promise.resolve(); });
}

const button = (name: string) => Array.from(container.querySelectorAll('button')).find(item => item.textContent?.trim() === name);
const press = async (name: string) => {
  const found = button(name);
  if (!found) throw new Error(`no button ${name}: ${container.textContent}`);
  await act(async () => { found.click(); await Promise.resolve(); });
};

describe('Settings → Ask when I arrive (ADR 0041 §13)', () => {
  it('says so where the device cannot ask, and offers no switch', async () => {
    await open(null);
    expect(container.textContent).toContain('This device cannot ask when you arrive.');
    expect(button('Turn on')).toBeUndefined();
    await open(phone(arrivalUnavailable));
    expect(container.textContent).toContain('This device cannot ask when you arrive.');
    expect(button('Turn on')).toBeUndefined();
  });

  it('is off until the member turns it on, and explains before the phone asks', async () => {
    const client = phone(off);
    await open(client);
    expect(container.textContent).toContain('Asking when you arrive is off.');
    expect(container.textContent).toContain('Nobody else can turn it on for you.');
    await press('Turn on');
    // The explanation comes first: nothing was asked of the phone yet.
    expect(client.change).not.toHaveBeenCalled();
    expect(container.textContent).toContain('To ask you this, your position stays on this phone.');
    expect(container.textContent).toContain('the question names no one and no address');
    const said = (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
    expect(said).toContain('sends the saved addresses on the schedule, today’s and later ones, to Apple, even when no map is opened');
    expect(container.textContent).toContain('Choose "Always"');
    // Cancelling changes nothing.
    await press('Cancel');
    expect(client.change).not.toHaveBeenCalled();
    await press('Turn on');
    await press('Continue');
    expect(client.change).toHaveBeenCalledWith({enabled: true, language: 'en'});
    expect(container.textContent).toContain('Asking when you arrive is on.');
  });

  it('stays off and says why when the phone refuses the position', async () => {
    const client = phone(off, async () => { throw new ArrivalError('denied'); });
    await open(client);
    await press('Turn on');
    await press('Continue');
    expect(container.textContent).toContain('Asking when you arrive is off.');
    expect(container.querySelector('[role="alert"], .ui-alert')?.textContent).toContain('Allow Location for it');
  });

  it('moves focus to the explanation, and back to the switch when it closes', async () => {
    const client = phone(off);
    await open(client);
    const heading = () => container.querySelector('.arrival-settings__explain h2');
    await press('Turn on');
    expect(heading()?.getAttribute('tabindex')).toBe('-1');
    expect(document.activeElement).toBe(heading());
    await press('Cancel');
    expect(document.activeElement).toBe(button('Turn on'));
    vi.mocked(client.change).mockRejectedValueOnce(new ArrivalError('denied'));
    await press('Turn on');
    await press('Continue');
    expect(document.activeElement).toBe(button('Turn on'));
    await press('Turn on');
    await press('Continue');
    expect(document.activeElement).toBe(button('Turn off'));
  });

  it('shows the distance, what the phone allows, and turns off', async () => {
    const client = phone({...on, location: 'when_in_use', notifications: false});
    await open(client);
    expect(container.textContent).toContain('2 addresses are watched right now.');
    expect(container.textContent).toContain('it asks only then');
    expect(container.textContent).toContain('Turn notifications on');
    const select = container.querySelector('select');
    expect(select?.value).toBe('150');
    expect(Array.from(select?.options ?? []).map(option => option.value)).toEqual(['50', '100', '150', '200', '250', '300', '400', '500']);
    expect(container.querySelector(`label[for="${select?.id}"]`)?.textContent).toBe('Distance from the address');
    await act(async () => { if (select) { select.value = '300'; select.dispatchEvent(new Event('change', {bubbles: true})); } await Promise.resolve(); });
    expect(client.change).toHaveBeenCalledWith({radiusM: 300, language: 'en'});
    await press('Turn off');
    expect(client.change).toHaveBeenLastCalledWith({enabled: false, language: 'en'});
    expect(container.textContent).toContain('Asking when you arrive is off.');
  });

  it('reads in European Portuguese', async () => {
    await open(phone(off), ['pt-PT']);
    for (let tries = 0; tries < 100 && !container.textContent?.includes('desativada'); tries += 1) {
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 20)); });
    }
    expect(container.textContent).toContain('A pergunta à chegada está desativada.');
    await press('Ativar');
    expect(container.textContent).toContain('Para esta pergunta, a sua localização fica neste telemóvel.');
  });
});
