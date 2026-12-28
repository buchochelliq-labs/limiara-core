// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {idleDelete} from './idleDelete.testing';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectsClient, type QuickAction, type ValidationRule} from './api';
import {ValidationRules} from './ObjectManager';
import {ObjectRecordPage} from './ObjectPages';
import {QuickActions} from './QuickActions';
import {messageHost} from './messageLink';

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

describe('an action that prepares a message, on the record page (ADR 0041 §9)', () => {
  afterEach(() => { vi.restoreAllMocks(); });
  const notice = () => container.querySelector('.action-message-notice');
  /** Win prepares a message; Recode, which asks for a field, does too. */
  async function withMessages(prepared: () => Promise<unknown>) {
    const client = await withActions();
    const listed = client.quickActions.bind(client);
    client.quickActions = async (apiName, signal) => (await listed(apiName, signal)).map(action => ({...action, message: true}));
    const prepare = vi.fn(prepared);
    client.prepareActionMessage = prepare as ObjectsClient['prepareActionMessage'];
    return {client, prepare};
  }

  it('in the iPhone app, saves, then opens Messages with the prepared text, as My day does', async () => {
    vi.spyOn(messageHost, 'onPhone').mockResolvedValue(true);
    const opened = vi.spyOn(messageHost, 'open').mockResolvedValue('opened');
    const {client, prepare} = await withMessages(async () => ({status: 'ready', to: '+351912345678', body: 'Hi Maria'}));
    const run = vi.spyOn(client, 'runQuickAction');
    await page(client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    await settle();
    expect(run).toHaveBeenCalledTimes(1);
    expect(prepare).toHaveBeenCalledWith('custom:project', apollo, 'win', 'en');
    expect(opened).toHaveBeenCalledWith('+351912345678', 'Hi Maria');
    expect(notice()?.querySelector('p')?.textContent).toBe('Your message is ready in Messages. Nothing is sent until you send it.');
    expect(notice()?.querySelector('button')?.textContent).toBe('Open Messages');
    expect(notice()?.querySelector('a')).toBeNull();
  });

  it('does the same after an action that asks for a field is saved', async () => {
    vi.spyOn(messageHost, 'onPhone').mockResolvedValue(true);
    const opened = vi.spyOn(messageHost, 'open').mockResolvedValue('not_opened');
    const {client, prepare} = await withMessages(async () => ({status: 'ready', to: '+351912345678', body: 'Hi Maria'}));
    await page(client, gemini);
    await act(async () => { button('Recode')?.click(); });
    await settle();
    expect(prepare).not.toHaveBeenCalled();
    const form = container.querySelector('form');
    await act(async () => { form?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    await settle();
    await settle();
    expect(prepare).toHaveBeenCalledWith('custom:project', gemini, 'recode', 'en');
    expect(opened).toHaveBeenCalledTimes(1);
    expect(notice()?.querySelector('p')?.textContent).toBe('Saved. Your message is written. Open Messages to read it and send it; nothing is sent until you do.');
  });

  it('prepares nothing when the save is refused, nor at a Confirm step\'s first press', async () => {
    vi.spyOn(messageHost, 'onPhone').mockResolvedValue(true);
    const opened = vi.spyOn(messageHost, 'open').mockResolvedValue('opened');
    const {client, prepare} = await withMessages(async () => ({status: 'ready', to: '+351912345678', body: 'Hi Maria'}));
    const run = vi.spyOn(client, 'runQuickAction').mockRejectedValue(new ObjectsApiError('denied'));
    await page(client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    await settle();
    expect(run).toHaveBeenCalledTimes(1);
    expect(prepare).not.toHaveBeenCalled();
    expect(notice()).toBeNull();
    act(() => root.unmount());
    root = createRoot(container);
    const confirming = await withMessages(async () => ({status: 'ready', to: '+351912345678', body: 'Hi Maria'}));
    const listed = confirming.client.quickActions.bind(confirming.client);
    confirming.client.quickActions = async (apiName, signal) => (await listed(apiName, signal)).map(action => ({...action, confirm: true}));
    const confirmed = vi.spyOn(confirming.client, 'runQuickAction');
    await page(confirming.client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    // The first press only asks.
    expect(confirmed).not.toHaveBeenCalled();
    expect(confirming.prepare).not.toHaveBeenCalled();
    expect(opened).not.toHaveBeenCalled();
    await act(async () => { button('Confirm')?.click(); });
    await settle();
    await settle();
    expect(confirmed).toHaveBeenCalledTimes(1);
    expect(confirming.prepare).toHaveBeenCalledTimes(1);
    expect(opened).toHaveBeenCalledTimes(1);
  });

  it('runs once however often it is pressed at once', async () => {
    vi.spyOn(messageHost, 'onPhone').mockResolvedValue(true);
    const opened = vi.spyOn(messageHost, 'open').mockResolvedValue('opened');
    const {client, prepare} = await withMessages(async () => ({status: 'ready', to: '+351912345678', body: 'Hi Maria'}));
    const run = vi.spyOn(client, 'runQuickAction');
    await page(client, apollo);
    const win = button('Win');
    // Both presses land before the page draws again.
    await act(async () => { win?.click(); win?.click(); });
    await settle();
    await settle();
    expect(run).toHaveBeenCalledTimes(1);
    expect(prepare).toHaveBeenCalledTimes(1);
    expect(opened).toHaveBeenCalledTimes(1);
  });

  it('offers to prepare the message again when it could not be, without running the action again', async () => {
    vi.spyOn(messageHost, 'onPhone').mockResolvedValue(true);
    const opened = vi.spyOn(messageHost, 'open').mockResolvedValue('opened');
    let attempts = 0;
    const {client, prepare} = await withMessages(async () => {
      attempts += 1;
      if (attempts === 1) throw new ObjectsApiError('unavailable');
      return {status: 'ready', to: '+351912345678', body: 'Hi Maria'};
    });
    const run = vi.spyOn(client, 'runQuickAction');
    await page(client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    await settle();
    expect(notice()?.querySelector('p')?.textContent).toBe('Saved. The message could not be prepared.');
    await act(async () => { button('Prepare message')?.click(); });
    await settle();
    await settle();
    expect(run).toHaveBeenCalledTimes(1);
    expect(prepare).toHaveBeenCalledTimes(2);
    expect(opened).toHaveBeenCalledTimes(1);
    expect(notice()?.querySelector('p')?.textContent).toBe('Your message is ready in Messages. Nothing is sent until you send it.');
  });

  it('only saves anywhere else, and says when no message could be prepared', async () => {
    const onPhone = vi.spyOn(messageHost, 'onPhone').mockResolvedValue(false);
    const opened = vi.spyOn(messageHost, 'open').mockResolvedValue('opened');
    const {client, prepare} = await withMessages(async () => ({status: 'no_number'}));
    await page(client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    await settle();
    expect(prepare).not.toHaveBeenCalled();
    expect(notice()).toBeNull();
    act(() => root.unmount());
    root = createRoot(container);
    onPhone.mockResolvedValue(true);
    const again = await withMessages(async () => ({status: 'no_number'}));
    await page(again.client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    await settle();
    expect(opened).not.toHaveBeenCalled();
    expect(notice()?.querySelector('p')?.textContent).toBe('Saved. No message could be prepared: there is no phone number you can see to send it to.');
    expect(notice()?.querySelector('button')).toBeNull();
  });
});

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

describe('one-press actions on the record page: confirming, refusals and focus', () => {
  it('asks for a second press on an action that confirms, even with nothing to ask', async () => {
    const client = await withActions();
    const actions = await client.quickActions('custom:project');
    vi.spyOn(client, 'quickActions').mockResolvedValue(actions.map(action => action.name === 'win' ? {...action, confirm: true} : action));
    const run = vi.spyOn(client, 'runQuickAction');
    await page(client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    expect(run).not.toHaveBeenCalled();
    const confirm = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find(item => item.getAttribute('aria-label')?.replace(/[\u2068\u2069]/g, '') === 'Confirm Win');
    expect(confirm?.textContent).toBe('Confirm');
    await act(async () => { confirm?.click(); });
    await settle();
    expect(run).toHaveBeenCalledWith('custom:project', apollo, 'win', 1, {});
  });

  it('keeps focus on a pressed one-press action, which says it is unavailable rather than being disabled', async () => {
    const client = await withActions();
    let finish: () => void = () => undefined;
    vi.spyOn(client, 'runQuickAction').mockImplementation(() => new Promise(resolve => { finish = () => resolve(undefined as never); }));
    await page(client, apollo);
    const win = button('Win');
    win?.focus();
    await act(async () => { win?.click(); });
    expect(win?.disabled).toBe(false);
    expect(win?.getAttribute('aria-disabled')).toBe('true');
    expect(document.activeElement).toBe(win);
    await act(async () => { finish(); });
  });

  it('says a conflict in the member\'s language, and reads the record again', async () => {
    const client = await withActions();
    await page(client, apollo);
    const get = vi.spyOn(client, 'getRecord');
    vi.spyOn(client, 'runQuickAction').mockRejectedValueOnce(new ObjectsApiError('conflict', 'records.version_conflict'));
    await act(async () => { button('Win')?.click(); });
    await settle();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('Someone changed this record since you opened it');
    expect(get).toHaveBeenCalled();
  });

  it('reads the record again when the action is no longer offered', async () => {
    const client = await withActions();
    await page(client, apollo);
    await client.updateRecord('custom:project', apollo, 1, {'custom:status': 'won'});
    vi.spyOn(client, 'runQuickAction').mockRejectedValueOnce(new ObjectsApiError('conflict', 'quick_actions.not_offered'));
    await act(async () => { button('Win')?.click(); });
    await settle();
    await settle();
    // Read again: now Won, so Win is gone and Recode is offered.
    expect(buttons()).not.toContain('Win');
    expect(buttons()).toContain('Recode');
  });

  it('never shows a raw error message', async () => {
    const client = await withActions();
    await page(client, apollo);
    vi.spyOn(client, 'runQuickAction').mockRejectedValueOnce(new Error('socket hang up at 0x1f'));
    await act(async () => { button('Win')?.click(); });
    await settle();
    const alert = container.querySelector('[role="alert"]')?.textContent ?? '';
    expect(alert).not.toContain('socket hang up');
    expect(alert).toContain('could not be run');
  });
});

describe('what a refusal and a synced device show on the record page', () => {
  it('names the field a one-press action needs', async () => {
    const client = await withActions();
    vi.spyOn(client, 'runQuickAction').mockRejectedValueOnce(new ObjectsApiError('invalid', 'validation.failed', [{field: 'custom:code', code: 'records.value_required', detail: 'Code is required'}]));
    await page(client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    expect(container.querySelector('[role="alert"]')?.textContent?.replace(/[\u2068\u2069]/g, '')).toContain('Code: This field is required.');
  });

  it('names no field the member cannot see', async () => {
    const client = await withActions();
    vi.spyOn(client, 'runQuickAction').mockRejectedValueOnce(new ObjectsApiError('invalid', 'validation.failed', [{field: 'custom:hidden_reason', code: 'records.value_required', detail: 'Reason is required'}]));
    await page(client, apollo);
    await act(async () => { button('Win')?.click(); });
    await settle();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('This field is required.');
    expect(container.textContent).not.toContain('hidden_reason');
  });

  it('offers Archive where it can be done, and not on a device whose server decides', async () => {
    const client = createFixtureObjectsClient();
    await page(client, apollo);
    expect(buttons()).toContain('Archive');
    await act(async () => { root.render(<ObjectRecordPage client={client} apiName="custom:project" recordId={apollo} onNavigate={vi.fn()} synced />); });
    await settle();
    expect(buttons()).not.toContain('Archive');
    expect(buttons()).toContain('Edit');
  });
});

describe('a path step a rule refuses', () => {
  it('shows the rule\'s message, keeps the record as it is, and reads it again', async () => {
    const client = createFixtureObjectsClient();
    await page(client, gemini);
    const get = vi.spyOn(client, 'getRecord');
    vi.spyOn(client, 'updateRecord').mockRejectedValueOnce(new ObjectsApiError('invalid', 'validation.failed', [{field: 'custom:status', code: 'records.validation_rule', detail: 'A won project stays won.'}]));
    await act(async () => { Array.from(container.querySelectorAll<HTMLButtonElement>('.record-path button')).find(item => item.textContent?.startsWith('Open'))?.click(); });
    await settle();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('A won project stays won.');
    expect(container.textContent).toContain('Closed as Won (100%).');
    expect(get).toHaveBeenCalled();
  });
});

describe('an update action left with presets and no fields', () => {
  it('warns that it will run at one press', async () => {
    const client = createFixtureObjectsClient();
    const object = await client.describe('custom:project');
    const recode: QuickAction = {name: 'recode', label: 'Recode', kind: 'update', position: 0, targetObject: null, targetField: null, fields: ['custom:code'], presets: {'custom:status': 'won'}, version: 1, offeredWhen: null, ownerPlugin: null, confirm: false};
    vi.spyOn(client, 'quickActions').mockResolvedValue([recode]);
    await act(async () => { root.render(<QuickActions client={client} object={object} deletion={idleDelete('action')} onNotice={vi.fn()} />); });
    await settle();
    await act(async () => { button('Edit')?.click(); });
    await settle();
    expect(container.textContent).not.toContain('runs at one press');
    const code = Array.from(container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')).find(box => box.checked);
    await act(async () => { code?.click(); });
    expect(container.textContent).toContain('With no fields, this action runs at one press and sets its presets straight away.');
  });
});

describe('a quick action that does nothing', () => {
  it('is refused with the engine\'s message when it neither asks for a field nor sets a preset', async () => {
    const client = createFixtureObjectsClient();
    const object = await client.describe('custom:project');
    const create = vi.spyOn(client, 'createQuickAction');
    await act(async () => { root.render(<QuickActions client={client} object={object} deletion={idleDelete('action')} onNotice={vi.fn()} />); });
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
    const owned: QuickAction = {name: 'win', label: 'Win', kind: 'update', position: 0, targetObject: null, targetField: null, fields: [], presets: {'custom:status': 'won'}, version: 1, offeredWhen: {field: 'custom:status', values: ['open']}, ownerPlugin: 'example.work', confirm: false};
    const own: QuickAction = {...owned, name: 'mine', label: 'Mine', fields: ['custom:code'], presets: {}, offeredWhen: null, ownerPlugin: null};
    vi.spyOn(client, 'quickActions').mockResolvedValue([owned, own]);
    await act(async () => { root.render(<QuickActions client={client} object={object} deletion={idleDelete('action')} onNotice={vi.fn()} />); });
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
    await act(async () => { root.render(<ValidationRules client={client} object={object} deletion={idleDelete('rule')} onNotice={vi.fn()} />); });
    await settle();
    const row = container.querySelector('tbody tr');
    expect(row?.textContent?.replace(/[\u2068\u2069]/g, '')).toContain('Kept by the example.work plugin');
    expect(row?.querySelectorAll('button')).toHaveLength(0);
    expect(row?.querySelector<HTMLInputElement>('input[type="checkbox"]')?.disabled).toBe(false);
  });
});
