// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {createFixtureObjectsClient, createObjectsApiClient, ObjectsApiError, type ObjectsClient, type ValidationRule} from './api';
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
const section = () => container.querySelector('[aria-labelledby="rules-heading"]')!;
const button = (name: string) => [...container.querySelectorAll('button')].find(item => (item.getAttribute('aria-label') ?? words(item)).replace(/[\u2066-\u2069]/g, '') === name);
const question = () => container.querySelector<HTMLDialogElement>('dialog.ui-question');
const says = () => [...question()?.querySelectorAll('h2, p, button') ?? []].map(words);
/** What the rules' own section shows, and what it announces. */
const notice = () => words(section().querySelector('.object-page__notice'));
const announced = () => [...container.querySelectorAll('.sr-only[aria-live="polite"]:not([role])')].map(words).join('');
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

const rule = (name: string, more: Partial<ValidationRule> = {}): ValidationRule => ({name, description: null, condition: 'ISBLANK(name)', message: 'No', errorField: null, active: true, version: 3, ...more});
// The engine takes letters, digits and underscores only; the page must not count on it.
const name = 'has_<b>budget</b>';
async function open(rules: ValidationRule[] = [rule(name), rule('other')], language = 'en-GB') {
  const client = createFixtureObjectsClient();
  let kept = rules;
  const validationRules = vi.spyOn(client, 'validationRules').mockImplementation(async () => structuredClone(kept));
  const deleteRule = vi.spyOn(client, 'deleteValidationRule').mockImplementation(async (_object, gone) => { kept = kept.filter(item => item.name !== gone); });
  await act(async () => { root.render(<LanguageProvider preferred={[language]}><ObjectManagerDetail client={client} apiName="custom:project" onNavigate={() => undefined} /></LanguageProvider>); });
  await vi.waitFor(async () => { await settle(); if (!section()?.querySelector('tbody')) throw new Error('not yet'); });
  return {client, validationRules, deleteRule, set: (next: ValidationRule[]) => { kept = next; }};
}
async function again() { act(() => root.unmount()); root = createRoot(container); }
const ask = () => press(`Delete ${name}`);

describe('deleting a validation rule asks first', () => {
  it('names the rule as inert text, says what stops and what stays, and deletes the version shown', async () => {
    const {deleteRule} = await open();
    await ask();
    expect(says()).toEqual([`Delete the rule “${name}”?`, 'Saves will no longer be checked against it. Records already saved stay as they are.', 'This cannot be undone.', 'Delete rule', 'Cancel']);
    expect(question()?.querySelector('h2 bdi')?.textContent).toBe(name);
    expect(question()?.querySelector('b')).toBeNull();
    expect(words(document.activeElement)).toBe('Cancel');
    expect(deleteRule).not.toHaveBeenCalled();
    await answer('Delete rule');
    expect(deleteRule.mock.calls).toEqual([['custom:project', name, 3, expect.any(AbortSignal)]]);
    expect([notice(), announced()]).toEqual([`${name} was deleted.`, `${name} was deleted.`]);
    expect(button(`Delete ${name}`)).toBeUndefined();
    expect(button('Delete other')).toBeDefined();
    expect(document.activeElement?.id).toBe('rules-heading');
  });

  it('does not say that a rule which is switched off checks saves', async () => {
    await open([rule(name, {active: false})]);
    await ask();
    expect(says()[1]).toBe('It is switched off, so it checks no saves now. Records already saved stay as they are.');
  });

  it('is no by Cancel, Escape, Back and a tap beside it, and gives the focus back', async () => {
    const {deleteRule} = await open();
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
      expect(document.activeElement, way).toBe(button(`Delete ${name}`));
    }
    expect(deleteRule).not.toHaveBeenCalled();
  });

  it('deletes once for two taps, shows that it does, and takes no other meanwhile', async () => {
    const {deleteRule} = await open();
    let finish: () => void = () => undefined;
    deleteRule.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    await act(async () => { button(`Delete ${name}`)!.click(); button(`Delete ${name}`)!.click(); });
    await act(async () => { button('Delete rule')!.click(); });
    expect(deleteRule).not.toHaveBeenCalled();
    clock += 1000;
    const yes = button('Delete rule')!;
    await act(async () => { yes.click(); yes.click(); });
    expect(words(section().querySelector('.object-delete__run'))).toBe('Deleting…');
    expect([...container.querySelectorAll('.sr-only[role="status"]')].map(words).join('')).toBe('Deleting the rule…');
    expect(button(`Delete ${name}`)?.getAttribute('aria-busy')).toBe('true');
    expect(button('Delete other')?.getAttribute('aria-disabled')).toBe('true');
    await press('Delete other');
    expect(question()).toBeNull();
    await act(async () => { finish(); });
    await settle();
    expect(deleteRule).toHaveBeenCalledTimes(1);
  });

  it('gives up on an answer that never comes, and loads the rules again', async () => {
    const {deleteRule, validationRules} = await open();
    let given: AbortSignal | undefined;
    deleteRule.mockImplementation((_object, _name, _version, signal) => { given = signal; return new Promise(() => undefined); });
    await ask();
    clock += 1000;
    const before = validationRules.mock.calls.length;
    vi.useFakeTimers();
    await act(async () => { button('Delete rule')!.click(); });
    await act(async () => { await vi.advanceTimersByTimeAsync(29_000); });
    expect(given?.aborted).toBe(false);
    await act(async () => { await vi.advanceTimersByTimeAsync(1_100); });
    expect(given?.aborted).toBe(true);
    expect(notice()).toBe(`No clear answer came, so ${name} may or may not have been deleted. If it is still in the list, try again in a moment.`);
    expect(validationRules.mock.calls.length).toBeGreaterThan(before);
  });

  it('says why it was not deleted, each time, and keeps the focus on its button', async () => {
    const {deleteRule, validationRules} = await open();
    const before = validationRules.mock.calls.length;
    const twice = [new ObjectsApiError('denied', 'auth.permission_denied'), `${name} was not deleted, because you do not have permission.`] as const;
    for (const [reason, said] of [
      twice, twice,
      [new ObjectsApiError('unavailable'), `No clear answer came, so ${name} may or may not have been deleted. If it is still in the list, try again in a moment.`],
      [new ObjectsApiError('denied', 'sync.server_only'), `${name} was not deleted, because rules cannot be deleted in this app. Delete it in the browser instead.`],
      [new ObjectsApiError('invalid', 'validation.failed'), `${name} could not be deleted.`],
    ] as const) {
      let fail: () => void = () => undefined;
      deleteRule.mockImplementationOnce(() => new Promise((_, reject) => { fail = () => reject(reason); }));
      await ask();
      await answer('Delete rule');
      // Gone while it tries, so that the same refusal is announced again.
      expect([notice(), announced()]).toEqual(['', '']);
      await act(async () => { fail(); });
      await settle();
      expect([notice(), announced()]).toEqual([said, said]);
      expect(document.activeElement).toBe(button(`Delete ${name}`));
    }
    expect(validationRules).toHaveBeenCalledTimes(before);
  });

  it('loads the rules again when the rule changed, went or became a plugin’s meanwhile', async () => {
    for (const [reason, said] of [
      [new ObjectsApiError('conflict', 'records.version_conflict'), `${name} was not deleted, because it changed meanwhile. Check it, then try again.`],
      [new ObjectsApiError('missing', 'resource.unavailable'), `${name} is no longer here: it was already deleted, or you no longer have access to it.`],
      [new ObjectsApiError('conflict', 'objects.plugin_owned'), `${name} was not deleted, because a plugin keeps it.`],
      [new SyntaxError('Unexpected end of JSON input'), `No clear answer came, so ${name} may or may not have been deleted. If it is still in the list, try again in a moment.`],
    ] as const) {
      const {deleteRule, validationRules} = await open();
      const before = validationRules.mock.calls.length;
      deleteRule.mockRejectedValueOnce(reason);
      await ask();
      await answer('Delete rule');
      expect(notice()).toBe(said);
      expect(validationRules.mock.calls.length).toBeGreaterThan(before);
      expect(document.activeElement?.id).toBe('rules-heading');
      await again();
    }
  });

  it('asks about the rule as it is now, not as it was when the page opened', async () => {
    const {client, deleteRule, set} = await open();
    vi.spyOn(client, 'updateValidationRule').mockImplementation(async () => { set([rule(name, {active: false, version: 4})]); return rule(name); });
    await act(async () => { section().querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(); });
    await settle();
    await ask();
    expect(says()[1]).toContain('switched off');
    await answer('Delete rule');
    expect(deleteRule.mock.calls[0]?.[2]).toBe(4);
  });

  it('keeps a rule the member is writing, and closes the form of the one deleted', async () => {
    await open();
    await press('New rule');
    await ask();
    await answer('Delete rule');
    expect(section().querySelector('form')).not.toBeNull();
    await again();
    await open();
    await press(`Edit ${name}`);
    await ask();
    await answer('Delete rule');
    expect(section().querySelector('form')).toBeNull();
  });

  it('leaves the focus with a member who moved on, and says nothing to one who left', async () => {
    const {deleteRule, validationRules} = await open();
    let finish: () => void = () => undefined;
    deleteRule.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    await ask();
    await answer('Delete rule');
    const link = container.querySelector<HTMLElement>('.page-header__breadcrumb a')!;
    link.focus();
    await act(async () => { finish(); });
    await settle();
    expect(notice()).toContain('was deleted');
    expect(document.activeElement).toBe(link);
    await ask();
    await answer('Delete rule');
    const before = validationRules.mock.calls.length;
    await again();
    await act(async () => { finish(); });
    await settle();
    expect(validationRules).toHaveBeenCalledTimes(before);
  });

  it('asks in Portuguese', async () => {
    await open([rule(name)], 'pt-PT');
    await vi.waitFor(async () => { await settle(); if (!button(`Eliminar ${name}`)) throw new Error('not yet'); });
    await press(`Eliminar ${name}`);
    expect(says()).toEqual([`Eliminar a regra “${name}”?`, 'Ao guardar, os registos deixam de ser verificados por ela. Os registos já guardados ficam como estão.', 'Não é possível anular.', 'Eliminar regra', 'Cancelar']);
  });

  it('offers no Delete for a plugin’s own rule', async () => {
    await open([rule(name, {ownerPlugin: 'platform.sales'}), rule('other')]);
    expect(button(`Delete ${name}`)).toBeUndefined();
    expect(button('Delete other')).toBeDefined();
  });
});

it('gives the deletion its time limit', async () => {
  const fetcher = vi.fn(async (..._args: Parameters<typeof fetch>) => new Response('{}', {status: 200, headers: {'content-type': 'application/json'}}));
  const controller = new AbortController();
  await (createObjectsApiClient('w1', fetcher) as ObjectsClient).deleteValidationRule('custom:project', 'a_rule', 2, controller.signal);
  expect(fetcher.mock.calls[0]?.[0]).toBe('/api/v1/workspaces/w1/objects/custom%3Aproject/validation-rules/a_rule?expected_version=2');
  expect(fetcher.mock.calls[0]?.[1]?.signal).toBe(controller.signal);
});
