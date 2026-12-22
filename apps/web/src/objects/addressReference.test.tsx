// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {AddressInput} from './AddressField';
import {addressDraft, draftPart} from './address';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const cottage = {unit: 'Flat 2', building: 'Rose Cottage', line1: '12 High Street', locality: 'Ambleside', postcode: 'LA22 0AA', country: 'GB', reference_type: 'uprn', reference: '100023336956'};

let host: HTMLDivElement;
let root: Root;
let value: string[];

async function mount(start: unknown) {
  value = addressDraft(start);
  const render = () => root.render(<AddressInput label="Site address" locale="en" value={value} onChange={next => { value = next; render(); }} />);
  await act(async () => render());
}

const input = (name: string) => host.querySelector<HTMLInputElement>(`input[name="${name}"]`) as HTMLInputElement;
const status = () => host.querySelector('[role="status"]');

async function typeInto(element: HTMLInputElement | HTMLSelectElement, text: string) {
  const prototype = element instanceof HTMLSelectElement ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
  await act(async () => {
    Object.getOwnPropertyDescriptor(prototype, 'value')?.set?.call(element, text);
    element.dispatchEvent(new Event(element instanceof HTMLSelectElement ? 'change' : 'input', {bubbles: true}));
  });
}

beforeEach(() => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

describe('clearing a property reference (ADR 0053 §4)', () => {
  it('has a polite live region that says nothing until a reference is cleared', async () => {
    await mount(cottage);
    expect(status()?.getAttribute('aria-live')).toBe('polite');
    expect(status()?.textContent).toBe('');
  });

  it('moves focus to the first part and says so when the member clears it', async () => {
    await mount(cottage);
    const clear = [...host.querySelectorAll('button')].find(button => button.textContent?.includes('Clear the property reference')) as HTMLButtonElement;
    clear.focus();
    await act(async () => clear.click());
    expect(draftPart(value, 'reference')).toBe('');
    expect(host.textContent).not.toContain('UPRN');
    // The button is gone: focus is on the first input of the country's order, not on the page.
    expect(document.activeElement).toBe(input('unit'));
    expect(status()?.textContent).toBe('Property reference cleared.');
  });

  it('says so when typing over the street, the town or the country clears it, and keeps focus where the member types', async () => {
    for (const name of ['line1', 'locality']) {
      await mount(cottage);
      input(name).focus();
      await typeInto(input(name), 'Somewhere else');
      expect(draftPart(value, 'reference'), name).toBe('');
      expect(status()?.textContent, name).toBe('Property reference cleared.');
      expect(document.activeElement).toBe(input(name));
    }
    await mount(cottage);
    await typeInto(host.querySelector('select') as HTMLSelectElement, 'PT');
    expect(draftPart(value, 'country')).toBe('PT');
    expect(draftPart(value, 'reference')).toBe('');
    expect(status()?.textContent).toBe('Property reference cleared.');
  });

  it('says nothing when there was no reference, or when the map position changes', async () => {
    await mount({...cottage, reference_type: undefined, reference: undefined});
    await typeInto(input('line1'), '14 High Street');
    expect(status()?.textContent).toBe('');
    await mount(cottage);
    await typeInto(host.querySelector<HTMLInputElement>('input[type="number"]') as HTMLInputElement, '54.4');
    expect(draftPart(value, 'reference')).toBe('100023336956');
    expect(status()?.textContent).toBe('');
  });
});
