// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot} from 'react-dom/client';
import {expect, it, vi} from 'vitest';
import {sourceText} from '../i18n';
import {createFixtureObjectsClient, ObjectsApiError} from './api';
import {SharingPanel} from './SharingPanel';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

it('names the field a refused transfer still needs, and leaves a rule its own words', async () => {
  const client = createFixtureObjectsClient();
  const object = await client.describe('custom:project');
  const record = {...await client.getRecord('custom:project', '0000000000000001'), rights: {read: true, edit: true, delete: true, share: false, transfer: true}};
  const container = document.createElement('div');
  document.body.append(container);
  const root = createRoot(container);
  const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  await act(async () => root.render(<SharingPanel client={client} object={object} record={record} onTransferred={() => undefined} />));
  await settle();
  const refuse = async (code: string, detail: string) => {
    vi.spyOn(client, 'changeOwner').mockRejectedValueOnce(new ObjectsApiError('invalid', 'validation.failed', [{field: 'custom:code', code, detail}]));
    const owner = container.querySelector('select') as HTMLSelectElement;
    await act(async () => { owner.value = [...owner.options].find(option => option.value)?.value ?? ''; owner.dispatchEvent(new Event('change', {bubbles: true})); });
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    await settle();
    return container.querySelector('[role="alert"]')?.textContent?.replace(/[\u2068\u2069]/g, '');
  };
  try {
    expect(await refuse('records.value_required', 'Code is required')).toBe(`Code: ${sourceText('issue.records.value_required')}`);
    expect(await refuse('records.validation_rule', 'A won project stays with its owner.')).toBe('A won project stays with its owner.');
  } finally {
    act(() => root.unmount());
    container.remove();
  }
});
