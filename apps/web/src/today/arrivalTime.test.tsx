// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot} from 'react-dom/client';
import {describe, expect, it} from 'vitest';
import {LanguageProvider, useT} from '../i18n';
import {aboutArrival} from './Journey';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

function About({at}: {at: number}) {
  const t = useT();
  return <p>{aboutArrival(t, {arrivesAt: at} as Parameters<typeof aboutArrival>[1], at - 60_000)}</p>;
}

async function said(hour: number): Promise<string> {
  const container = document.createElement('div');
  const root = createRoot(container);
  const at = new Date(2026, 11, 28, hour, 5).getTime();
  await act(async () => { root.render(<LanguageProvider preferred={['pt-PT']}><About at={at} /></LanguageProvider>); });
  for (let index = 0; index < 400 && !container.textContent?.startsWith('Cerca'); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  const text = container.textContent ?? '';
  act(() => root.unmount());
  return text.replace(/[\u2068\u2069]/g, '');
}

describe('the time of arrival in Portuguese', () => {
  it('takes one article at one o\'clock and another at every other hour', async () => {
    expect(await said(1)).toBe('Cerca da 01:05');
    expect(await said(13)).toBe('Cerca das 13:05');
    expect(await said(0)).toBe('Cerca das 00:05');
  });
});
