// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {createFixtureObjectsClient, createObjectsApiClient, ObjectsApiError, type Automation, type ObjectsClient, type QuickAction} from './api';
import {ObjectManagerDetail} from './ObjectManager';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLDivElement;
let clock: number;
beforeEach(() => {
  clock = 0;
  vi.spyOn(performance, 'now').mockImplementation(() => clock);
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.useRealTimers(); vi.restoreAllMocks(); });

const settle = () => act(async () => { for (let turn = 0; turn < 6; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
const words = (element: Element | null | undefined) => (element?.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
const button = (name: string) => [...container.querySelectorAll('button')].find(item => (item.getAttribute('aria-label') ?? words(item)).replace(/[\u2066-\u2069]/g, '') === name);
const question = () => container.querySelector<HTMLDialogElement>('dialog.ui-question');
const says = () => [...question()?.querySelectorAll('h2, p, button') ?? []].map(words);
async function press(name: string) {
  const found = button(name);
  if (!found) throw new Error(`no button ${name}`);
  found.focus();
  await act(async () => { found.click(); });
  await settle();
}
async function answer(name: string) {
  clock += 1000;
  const found = [...question()?.querySelectorAll('button') ?? []].find(item => words(item) === name);
  if (!found) throw new Error(`no answer ${name} in ${says().join(' | ')}`);
  await act(async () => { found.click(); });
  await settle();
}
async function again() { act(() => root.unmount()); root = createRoot(container); }

const action = (name: string, label: string, more: Partial<QuickAction> = {}): QuickAction => ({name, label, kind: 'update', position: 0, targetObject: null, targetField: null, fields: ['name'], presets: {}, version: 3, offeredWhen: null, ownerPlugin: null, confirm: false, ...more});
const automation = (name: string, more: Partial<Automation> = {}): Automation => ({name, description: null, trigger: 'create', timing: 'before_save', schedule: null, condition: null, actions: [], active: true, version: 3, ...more} as Automation);

/** What the two sections have in common, each with its own words. `shown` is what the member sees it called. */
const kinds = {
  'quick action': {
    heading: 'quick-actions-heading', shown: 'Mark <b>won</b>', sent: 'mark_won', confirm: 'Delete quick action', deleting: 'Deleting the quick action…', create: 'New quick action',
    stops: ['It will no longer be offered on records.', 'Records it already changed stay as they are.', 'This cannot be undone.'],
    serverOnly: 'because quick actions cannot be deleted in this app.', ask: 'Delete the quick action',
  },
  automation: {
    heading: 'automations-heading', shown: 'set_<b>code</b>', sent: 'set_<b>code</b>', confirm: 'Delete automation', deleting: 'Deleting the automation…', create: 'New automation',
    stops: ['It will no longer run.', 'What it already did stays as it is, but the list of its runs will no longer be shown.', 'This cannot be undone.'],
    serverOnly: 'because automations cannot be deleted in this app.', ask: 'Delete the automation',
  },
} as const;
type Kind = keyof typeof kinds;

async function open(kind: Kind, {language = 'en-GB', actions, automations}: {language?: string; actions?: QuickAction[]; automations?: Automation[]} = {}) {
  const client = createFixtureObjectsClient();
  let keptActions = actions ?? [action('mark_won', kinds['quick action'].shown), action('other', 'other')];
  let keptAutomations = automations ?? [automation(kinds.automation.sent), automation('other')];
  const loadActions = vi.spyOn(client, 'quickActions').mockImplementation(async () => structuredClone(keptActions));
  const loadAutomations = vi.spyOn(client, 'automations').mockImplementation(async () => structuredClone(keptAutomations));
  const removeAction = vi.spyOn(client, 'deleteQuickAction').mockImplementation(async (_object, gone) => { keptActions = keptActions.filter(item => item.name !== gone); });
  const removeAutomation = vi.spyOn(client, 'deleteAutomation').mockImplementation(async (_object, gone) => { keptAutomations = keptAutomations.filter(item => item.name !== gone); });
  if (kind === 'quick action') { keptAutomations = automations ?? []; } else { keptActions = actions ?? []; }
  await act(async () => { root.render(<LanguageProvider preferred={[language]}><ObjectManagerDetail client={client} apiName="custom:project" onNavigate={() => undefined} /></LanguageProvider>); });
  const section = () => container.querySelector(`[aria-labelledby="${kinds[kind].heading}"]`)!;
  await vi.waitFor(async () => { await settle(); if (!section()?.querySelector('tbody')) throw new Error('not yet'); });
  return {
    client, section,
    load: kind === 'quick action' ? loadActions : loadAutomations,
    remove: kind === 'quick action' ? removeAction : removeAutomation,
    setAutomations: (next: Automation[]) => { keptAutomations = next; },
    notice: () => words(section().querySelector('.object-page__notice')),
    announced: () => [...container.querySelectorAll('.sr-only[aria-live="polite"]:not([role])')].map(words).join(''),
  };
}

describe.each(Object.keys(kinds) as Kind[])('deleting a %s asks first', kind => {
  const {shown, sent, confirm, stops, heading} = kinds[kind];
  const ask = () => press(`Delete ${shown}`);

  it('names it as inert text, says what stops and what stays, and deletes the version shown', async () => {
    const {remove, notice, announced} = await open(kind);
    await ask();
    expect(says()).toEqual([`${kinds[kind].ask} “${shown}”?`, `${stops[0]} ${stops[1]}`, stops[2], confirm, 'Cancel']);
    expect(question()?.querySelector('h2 bdi')?.textContent).toBe(shown);
    expect(question()?.querySelector('b')).toBeNull();
    expect(words(document.activeElement)).toBe('Cancel');
    expect(remove).not.toHaveBeenCalled();
    await answer(confirm);
    expect(remove.mock.calls).toEqual([['custom:project', sent, 3, expect.any(AbortSignal)]]);
    expect([notice(), announced()]).toEqual([`${shown} was deleted.`, `${shown} was deleted.`]);
    expect(button(`Delete ${shown}`)).toBeUndefined();
    expect(button('Delete other')).toBeDefined();
    expect(document.activeElement?.id).toBe(heading);
  });

  it('is no by Cancel, Escape, Back and a tap beside it, and gives the focus back', async () => {
    const {remove} = await open(kind);
    const ways: Record<string, () => void> = {
      cancel: () => [...question()!.querySelectorAll('button')].at(-1)!.click(),
      escape: () => question()!.dispatchEvent(new Event('cancel', {cancelable: true})),
      back: () => window.dispatchEvent(new PopStateEvent('popstate')),
      beside: () => question()!.click(),
    };
    for (const [way, no] of Object.entries(ways)) {
      await ask();
      expect(question(), way).not.toBeNull();
      clock += 1000;
      await act(async () => { no(); });
      await settle();
      expect(question(), way).toBeNull();
      expect(document.activeElement, way).toBe(button(`Delete ${shown}`));
    }
    expect(remove).not.toHaveBeenCalled();
  });

  it('deletes once, shows that it does, and gives up on an answer that never comes', async () => {
    const {remove, section, notice, load} = await open(kind);
    let given: AbortSignal | undefined;
    remove.mockImplementation((_object, _name, _version, signal) => { given = signal; return new Promise(() => undefined); });
    await ask();
    clock += 1000;
    const before = load.mock.calls.length;
    vi.useFakeTimers();
    const yes = button(confirm)!;
    await act(async () => { yes.click(); yes.click(); });
    expect(remove).toHaveBeenCalledTimes(1);
    expect(words(section().querySelector('.object-delete__run'))).toBe('Deleting…');
    expect([...container.querySelectorAll('.sr-only[role="status"]')].map(words).join('')).toBe(kinds[kind].deleting);
    expect(button('Delete other')?.getAttribute('aria-disabled')).toBe('true');
    await act(async () => { await vi.advanceTimersByTimeAsync(30_100); });
    expect(given?.aborted).toBe(true);
    expect(notice()).toBe(`No clear answer came, so ${shown} may or may not have been deleted. If it is still in the list, try again in a moment.`);
    expect(load.mock.calls.length).toBeGreaterThan(before);
  });

  it('says why it was not deleted, each time, and keeps the focus on its button', async () => {
    const {remove, load, notice, announced} = await open(kind);
    const before = load.mock.calls.length;
    const denied = [new ObjectsApiError('denied', 'auth.permission_denied'), `${shown} was not deleted, because you do not have permission.`] as const;
    for (const [reason, said] of [
      denied, denied,
      [new ObjectsApiError('unavailable'), `No clear answer came, so ${shown} may or may not have been deleted. If it is still in the list, try again in a moment.`],
      [new ObjectsApiError('denied', 'sync.server_only'), `${shown} was not deleted, ${kinds[kind].serverOnly} Delete it in the browser instead.`],
      [new ObjectsApiError('invalid', 'validation.failed'), `${shown} could not be deleted.`],
    ] as const) {
      let fail: () => void = () => undefined;
      remove.mockImplementationOnce(() => new Promise((_, reject) => { fail = () => reject(reason); }));
      await ask();
      await answer(confirm);
      expect([notice(), announced()]).toEqual(['', '']);
      await act(async () => { fail(); });
      await settle();
      expect([notice(), announced()]).toEqual([said, said]);
      expect(document.activeElement).toBe(button(`Delete ${shown}`));
    }
    expect(load).toHaveBeenCalledTimes(before);
  });

  it('loads the list again when it changed or went meanwhile', async () => {
    for (const [reason, said] of [
      [new ObjectsApiError('conflict', 'records.version_conflict'), `${shown} was not deleted, because it changed meanwhile. Check it, then try again.`],
      [new ObjectsApiError('missing', 'resource.unavailable'), `${shown} is no longer here: it was already deleted, or you no longer have access to it.`],
      ...(kind === 'quick action' ? [[new ObjectsApiError('conflict', 'objects.plugin_owned'), `${shown} was not deleted, because a plugin keeps it.`] as const] : []),
      [new SyntaxError('Unexpected end of JSON input'), `No clear answer came, so ${shown} may or may not have been deleted. If it is still in the list, try again in a moment.`],
    ] as const) {
      const {remove, load, notice} = await open(kind);
      const before = load.mock.calls.length;
      remove.mockRejectedValueOnce(reason);
      await ask();
      await answer(confirm);
      expect(notice()).toBe(said);
      expect(load.mock.calls.length).toBeGreaterThan(before);
      expect(document.activeElement?.id).toBe(heading);
      await again();
    }
  });

  it('keeps one the member is writing, and closes the form of the one deleted', async () => {
    let {section} = await open(kind);
    await press(kinds[kind].create);
    await ask();
    await answer(confirm);
    expect(section().querySelector('form')).not.toBeNull();
    await again();
    ({section} = await open(kind));
    await press(`Edit ${shown}`);
    expect(section().querySelector('form')).not.toBeNull();
    await ask();
    await answer(confirm);
    expect(section().querySelector('form')).toBeNull();
  });
});

describe('the words of a quick action', () => {
  it('that makes records speak of those it made', async () => {
    await open('quick action', {actions: [action('add_task', 'Add task', {kind: 'create', targetObject: 'custom:task', targetField: 'custom:project'})]});
    await press('Delete Add task');
    expect(says()[1]).toBe('It will no longer be offered on records. Records it already made stay as they are.');
  });

  it('in Portuguese', async () => {
    await open('quick action', {language: 'pt-PT'});
    await vi.waitFor(async () => { await settle(); if (![...container.querySelectorAll('button')].some(item => words(item) === 'Eliminar')) throw new Error('not yet'); });
    await press('Eliminar Mark <b>won</b>');
    expect(says()).toEqual(['Eliminar a ação rápida “Mark <b>won</b>”?', 'Deixa de ser oferecida nos registos. Os registos que já alterou ficam como estão.', 'Não é possível anular.', 'Eliminar ação rápida', 'Cancelar']);
  });

  it('are not asked for a plugin’s own', async () => {
    await open('quick action', {actions: [action('start', 'Start', {ownerPlugin: 'example.work'}), action('other', 'other')]});
    expect(button('Delete Start')).toBeUndefined();
    expect(button('Delete other')).toBeDefined();
  });

  it('tell the rest of the page that the actions changed only once one may be gone', async () => {
    const {client, remove} = await open('quick action');
    const all = vi.mocked(client.quickActions);
    remove.mockRejectedValueOnce(new ObjectsApiError('denied', 'auth.permission_denied'));
    const before = all.mock.calls.length;
    await press('Delete other');
    await answer('Delete quick action');
    expect(all).toHaveBeenCalledTimes(before);
    await press('Delete other');
    await answer('Delete quick action');
    // The section's own list, and the one of "Assistant access".
    expect(all).toHaveBeenCalledTimes(before + 2);
  });
});

describe('the words of an automation', () => {
  const second = async (more: Partial<Automation>) => {
    await open('automation', {automations: [automation('late', more)]});
    await press('Delete late');
    const found = says()[1];
    await again();
    return found;
  };
  const past = 'What it already did stays as it is, but the list of its runs will no longer be shown.';
  const waiting = 'A run still waiting will not happen; one already under way may still finish.';

  it('speak of runs still waiting only for one that has them, and never of an end to what is switched off', async () => {
    expect(await second({timing: 'after_save'})).toBe(`It will no longer run. ${past}`);
    expect(await second({timing: 'async'})).toBe(`It will no longer run. ${waiting} ${past}`);
    expect(await second({timing: 'scheduled'})).toBe(`It will no longer run. ${waiting} ${past}`);
    expect(await second({active: false})).toBe(`It is switched off, so it does not run now. ${past}`);
    expect(await second({active: false, timing: 'scheduled'})).toBe(`It is switched off, so no new run starts. ${waiting} ${past}`);
  });

  it('in Portuguese', async () => {
    await open('automation', {language: 'pt-PT', automations: [automation('late', {timing: 'async'})]});
    await vi.waitFor(async () => { await settle(); if (![...container.querySelectorAll('button')].some(item => words(item) === 'Eliminar')) throw new Error('not yet'); });
    await press('Eliminar late');
    expect(says()).toEqual(['Eliminar a automatização “late”?', 'Deixa de ser executada. Uma execução ainda à espera não acontece; uma que já começou ainda pode terminar. O que já fez fica como está, mas a lista das suas execuções deixa de aparecer.', 'Não é possível anular.', 'Eliminar automatização', 'Cancelar']);
  });

  it('are followed by its runs going from the page, and not those of another', async () => {
    const {section} = await open('automation');
    const runs = () => section().querySelectorAll('[aria-expanded="true"]').length;
    const headings = () => [...section().querySelectorAll('h3')].map(words).join('|');
    await press('Runs of other');
    const shownRuns = headings();
    await press(`Delete ${kinds.automation.shown}`);
    await answer('Delete automation');
    expect(runs()).toBe(1);
    expect(headings()).toBe(shownRuns);
    await press('Delete other');
    await answer('Delete automation');
    expect(headings()).toBe('');
  });
});

it('gives both deletions their time limit', async () => {
  const fetcher = vi.fn(async (..._args: Parameters<typeof fetch>) => new Response('{}', {status: 200, headers: {'content-type': 'application/json'}}));
  const controller = new AbortController();
  const client: ObjectsClient = createObjectsApiClient('w1', fetcher);
  await client.deleteQuickAction('custom:project', 'an_action', 2, controller.signal);
  await client.deleteAutomation('custom:project', 'one', 5, controller.signal);
  expect(fetcher.mock.calls.map(call => call[0])).toEqual(['/api/v1/workspaces/w1/objects/custom%3Aproject/quick-actions/an_action?expected_version=2', '/api/v1/workspaces/w1/objects/custom%3Aproject/automations/one?expected_version=5']);
  for (const call of fetcher.mock.calls) expect(call[1]?.signal).toBe(controller.signal);
});
