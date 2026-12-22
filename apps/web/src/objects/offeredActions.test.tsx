// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectsClient, type QuickAction, type ValidationRule} from './api';
import {ValidationRules} from './ObjectManager';
import {ObjectRecordPage} from './ObjectPages';
import {QuickActions} from './QuickActions';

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

const apollo = '0000000000000001'; // Open
const gemini = '0000000000000002'; // Won
const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
const buttons = () => Array.from(container.querySelectorAll('.page-header button')).map(button => button.textContent);
const button = (label: string) => Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find(item => item.textContent === label);

async function withActions(): Promise<ObjectsClient> {
  const client = createFixtureObjectsClient();
  // One press from Open to Won, offered only while the record is Open; and one asking for the code, offered from Won.
  await client.createQuickAction('custom:project', {name: 'win', label: 'Win', kind: 'update', presets: {'custom:status': 'won'}, offered_when: {field: 'custom:status', values: ['open']}});
  await client.createQuickAction('custom:project', {name: 'recode', label: 'Recode', kind: 'update', fields: ['custom:code'], presets: {}, offered_when: {field: 'custom:status', values: ['won']}});
  return client;
}

async function page(client: ObjectsClient, id: string) {
  await act(async () => { root.render(<ObjectRecordPage client={client} apiName="custom:project" recordId={id} onNavigate={vi.fn()} />); });
  await settle();
  await settle();
}

describe('actions offered from some statuses on the record page (ADR 0041 §7)', () => {
  it('shows an action only while the record holds one of its values', async () => {
    const client = await withActions();
    await page(client, apollo);
    expect(buttons()).toContain('Win');
    expect(buttons()).not.toContain('Recode');
    act(() => root.unmount());
    root = createRoot(container);
    await page(client, gemini);
    expect(buttons()).not.toContain('Win');
    expect(buttons()).toContain('Recode');
  });

  it('runs an action that asks for nothing on one press, through its own route', async () => {
    const client = await withActions();
    const run = vi.spyOn(client, 'runQuickAction');
    const update = vi.spyOn(client, 'updateRecord');
    await page(client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    expect(run).toHaveBeenCalledWith('custom:project', apollo, 'win', 1, {});
    // The engine sets the preset; the page sends no ordinary save of its own.
    expect(update).toHaveBeenCalledTimes(1);
    expect(update).toHaveBeenCalledWith('custom:project', apollo, 1, {'custom:status': 'won'});
    // Now Won: Win is gone and Recode is offered.
    expect(buttons()).not.toContain('Win');
    expect(buttons()).toContain('Recode');
    expect(container.querySelector('[aria-live="polite"]')?.textContent?.replace(/[\u2068\u2069]/g, '')).toBe('Win: Apollo was saved.');
  });

  it('runs an action that asks for fields through its own route, sending only them', async () => {
    const client = await withActions();
    const run = vi.spyOn(client, 'runQuickAction');
    await page(client, gemini);
    await act(async () => { button('Recode')?.click(); });
    await settle();
    const code = container.querySelector<HTMLInputElement>('[role="dialog"] input');
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
      setter?.call(code, 'GE-2');
      code?.dispatchEvent(new Event('input', {bubbles: true}));
    });
    await act(async () => { button('Save')?.click(); });
    await settle();
    expect(run).toHaveBeenCalledWith('custom:project', gemini, 'recode', 1, {'custom:code': 'GE-2'});
  });

  it('says so when the action is no longer offered', async () => {
    const client = await withActions();
    await page(client, apollo);
    // Someone else wins it first.
    await client.updateRecord('custom:project', apollo, 1, {'custom:status': 'won'});
    vi.spyOn(client, 'runQuickAction').mockRejectedValueOnce(new ObjectsApiError('conflict', 'quick_actions.not_offered'));
    await act(async () => { button('Win')?.click(); });
    await settle();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('This action is no longer offered on this record.');
  });
});

describe('a quick action that does nothing', () => {
  it('is refused with the engine\'s message when it neither asks for a field nor sets a preset', async () => {
    const client = createFixtureObjectsClient();
    const object = await client.describe('custom:project');
    const create = vi.spyOn(client, 'createQuickAction');
    await act(async () => { root.render(<QuickActions client={client} object={object} onNotice={vi.fn()} />); });
    await settle();
    await act(async () => { button('New quick action')?.click(); });
    const label = Array.from(container.querySelectorAll<HTMLLabelElement>('label')).find(item => item.textContent === 'Label');
    const input = label?.htmlFor ? container.querySelector<HTMLInputElement>(`#${CSS.escape(label.htmlFor)}`) : null;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, 'Mark won');
      input?.dispatchEvent(new Event('input', {bubbles: true}));
    });
    await act(async () => { button('Add quick action')?.click(); });
    await settle();
    expect(create).toHaveBeenCalledWith('custom:project', expect.objectContaining({kind: 'update', fields: [], presets: {}}));
    expect(container.textContent).toContain('choose 1 to 20 fields, or none for an update action with presets');
    expect(await client.quickActions('custom:project')).toEqual([]);
    // With a preset and nothing to ask, it is a one-press action, and allowed.
    await expect(client.createQuickAction('custom:project', {name: 'mark_won', label: 'Mark won', kind: 'update', fields: [], presets: {'custom:status': 'won'}})).resolves.toMatchObject({fields: []});
  });
});

describe('a plugin\'s actions and rules in the Object Manager', () => {
  it('shows a plugin\'s action as the plugin\'s, without Edit or Delete', async () => {
    const client = createFixtureObjectsClient();
    const object = await client.describe('custom:project');
    const owned: QuickAction = {name: 'win', label: 'Win', kind: 'update', position: 0, targetObject: null, targetField: null, fields: [], presets: {'custom:status': 'won'}, version: 1, offeredWhen: {field: 'custom:status', values: ['open']}, ownerPlugin: 'example.work'};
    const own: QuickAction = {...owned, name: 'mine', label: 'Mine', fields: ['custom:code'], presets: {}, offeredWhen: null, ownerPlugin: null};
    vi.spyOn(client, 'quickActions').mockResolvedValue([owned, own]);
    await act(async () => { root.render(<QuickActions client={client} object={object} onNotice={vi.fn()} />); });
    await settle();
    const rows = Array.from(container.querySelectorAll('tbody tr'));
    expect(rows[0]?.textContent).toContain('Plugin');
    expect(rows[0]?.textContent?.replace(/[\u2068\u2069]/g, '')).toContain('Kept by the example.work plugin');
    expect(rows[0]?.querySelectorAll('button')).toHaveLength(0);
    expect(Array.from(rows[1]?.querySelectorAll('button') ?? []).map(item => item.textContent)).toEqual(['Edit', 'Delete']);
  });

  it('shows a plugin\'s rule as the plugin\'s, without Edit or Delete, and still lets it be switched off', async () => {
    const client = createFixtureObjectsClient();
    const object = await client.describe('custom:project');
    const owned: ValidationRule = {name: 'won_has_code', description: null, condition: 'ISBLANK(custom:code)', message: 'Add a code.', errorField: null, active: true, version: 1, ownerPlugin: 'example.work'};
    vi.spyOn(client, 'validationRules').mockResolvedValue([owned]);
    await act(async () => { root.render(<ValidationRules client={client} object={object} onNotice={vi.fn()} />); });
    await settle();
    const row = container.querySelector('tbody tr');
    expect(row?.textContent?.replace(/[\u2068\u2069]/g, '')).toContain('Kept by the example.work plugin');
    expect(row?.querySelectorAll('button')).toHaveLength(0);
    expect(row?.querySelector<HTMLInputElement>('input[type="checkbox"]')?.disabled).toBe(false);
  });
});
