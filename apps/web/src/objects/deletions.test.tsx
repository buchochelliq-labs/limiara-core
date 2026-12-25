// @vitest-environment happy-dom
/** What every deletion of the Object Manager does alike, whatever its words. */
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {createFixtureObjectsClient, ObjectsApiError, type Automation, type QuickAction, type ValidationRule} from './api';
import {useSectionOutcome, type SectionDelete} from './AskedDelete';
import {idleDelete} from './idleDelete.testing';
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
afterEach(() => { act(() => root.unmount()); container.remove(); vi.restoreAllMocks(); });

const settle = () => act(async () => { for (let turn = 0; turn < 8; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2066-\u2069]/g, '');
const button = (name: string) => [...container.querySelectorAll('button')].find(item => plain(item.getAttribute('aria-label') ?? item.textContent) === name);
const question = () => container.querySelector<HTMLDialogElement>('dialog.ui-question');
/** Every message on screen, wherever it is. */
const shown = () => [...container.querySelectorAll('.object-page__notice')].map(item => plain(item.textContent));
const announced = () => [...container.querySelectorAll('.sr-only[aria-live="polite"]:not([role])')].map(item => plain(item.textContent)).filter(Boolean);
async function press(name: string) {
  const found = button(name);
  if (!found) throw new Error(`no button ${name}`);
  found.focus();
  await act(async () => { found.click(); });
  await settle();
}
async function answer(index: number) {
  clock += 1000;
  await act(async () => { question()!.querySelectorAll<HTMLElement>('.ui-question__answers button')[index]!.click(); });
  await settle();
}

const kinds = {
  field: {heading: 'fields-heading', edit: null},
  rule: {heading: 'rules-heading', edit: 'Edit site'},
  'quick action': {heading: 'quick-actions-heading', edit: 'Edit site'},
  automation: {heading: 'automations-heading', edit: 'Edit site'},
} as const;
type Kind = keyof typeof kinds;

async function open(kind: Kind, also: readonly Kind[] = []) {
  const client = createFixtureObjectsClient();
  await client.createField('custom:project', {name: 'site', label: kind === 'field' ? 'site' : 'Place', field_type: 'text'});
  const described = await client.describe('custom:project');
  let gone = false;
  let finish: (error?: unknown) => void = () => undefined;
  const remove = vi.fn((..._args: unknown[]) => new Promise<void>((resolve, reject) => { finish = error => { if (error) reject(error); else { gone = true; resolve(); } }; }));
  const only = <Item,>(of: Kind, item: Item) => async () => (kind === of && !gone) || also.includes(of) ? [structuredClone(item)] : [];
  vi.spyOn(client, 'describe').mockImplementation(async () => structuredClone({...described, fields: described.fields.filter(field => !(gone && kind === 'field' && field.apiName === 'custom:site'))}));
  vi.spyOn(client, 'updateField').mockImplementation(async () => described.fields[0]!);
  vi.spyOn(client, 'previewFieldDeletion').mockResolvedValue({files: 0, quickActions: 0});
  const rule: ValidationRule = {name: 'site', description: null, condition: 'TRUE', message: 'No', errorField: null, active: true, version: 1};
  const action: QuickAction = {name: 'site', label: 'site', kind: 'update', position: 0, targetObject: null, targetField: null, fields: ['name'], presets: {}, version: 1, offeredWhen: null, ownerPlugin: null, confirm: false};
  const automation: Automation = {name: 'site', description: null, trigger: 'create', timing: 'before_save', schedule: null, condition: null, actions: [], active: true, version: 1};
  vi.spyOn(client, 'validationRules').mockImplementation(only('rule', rule));
  vi.spyOn(client, 'quickActions').mockImplementation(only('quick action', action));
  vi.spyOn(client, 'automations').mockImplementation(only('automation', automation));
  for (const name of ['deleteField', 'deleteValidationRule', 'deleteQuickAction', 'deleteAutomation'] as const) vi.spyOn(client, name).mockImplementation(remove);
  await act(async () => { root.render(<LanguageProvider preferred={['en-GB']}><ObjectManagerDetail client={client} apiName="custom:project" onNavigate={() => undefined} /></LanguageProvider>); });
  await vi.waitFor(async () => { await settle(); if (!button('Delete site')) throw new Error('not yet'); });
  return {
    client, remove,
    done: async (error?: unknown) => { await act(async () => { finish(error); }); await settle(); },
    /** Something else the member saves, after which the whole object loads again. */
    saveElsewhere: async () => { await act(async () => { container.querySelector<HTMLInputElement>('input[aria-label^="Track history of"]')!.click(); }); await settle(); },
  };
}
const denied = () => new ObjectsApiError('denied', 'auth.permission_denied');

describe.each(Object.keys(kinds) as Kind[])('deleting a %s', kind => {
  it('brings a refusal on screen, and not again when the page draws it again', async () => {
    const {done, saveElsewhere} = await open(kind);
    const brought: string[] = [];
    vi.spyOn(Element.prototype, 'scrollIntoView').mockImplementation(function (this: Element, how) { brought.push(`${plain(this.textContent)} ${JSON.stringify(how)}`); });
    await press('Delete site');
    await answer(0);
    await done(denied());
    await vi.waitFor(() => { expect(brought).toEqual(['site was not deleted, because you do not have permission. {"block":"nearest"}']); }, {timeout: 5_000});
    await saveElsewhere();
    expect(brought).toHaveLength(1);
  });

  it('says what came of it when the object loaded again meanwhile', async () => {
    const {done, saveElsewhere} = await open(kind);
    await press('Delete site');
    await answer(0);
    await saveElsewhere();
    expect(button('Delete site')).toBeDefined();
    await done();
    expect(announced()).toEqual([expect.stringMatching(/^site was deleted\./)]);
    expect(shown()).toEqual(announced());
    expect(button('Delete site')).toBeUndefined();
    expect(document.querySelectorAll('.object-delete__run')).toHaveLength(0);
  });

  it('still asks when the object loads again behind the question, and gives the focus back to the new button', async () => {
    const {remove, saveElsewhere} = await open(kind);
    const before = button('Delete site');
    await press('Delete site');
    await saveElsewhere();
    expect(question()).not.toBeNull();
    await answer(1);
    expect(question()).toBeNull();
    expect(button('Delete site')).not.toBe(before);
    expect(document.activeElement).toBe(button('Delete site'));
    expect(remove).not.toHaveBeenCalled();
  });

  it('does so among others of the same name', async () => {
    const {saveElsewhere} = await open(kind, ['rule', 'quick action', 'automation']);
    const mine = () => {
      const heading = document.getElementById(kinds[kind].heading)!;
      return [...heading.closest('section')!.querySelectorAll<HTMLElement>('button')].find(item => plain(item.getAttribute('aria-label')) === 'Delete site')!;
    };
    mine().focus();
    await act(async () => { mine().click(); });
    await settle();
    await saveElsewhere();
    await answer(1);
    expect(document.activeElement).toBe(mine());
  });

  it('has one message on the page: the last one', async () => {
    const {client, done, saveElsewhere} = await open(kind);
    await saveElsewhere();
    expect(shown()).toEqual([expect.stringContaining('history')]);
    await press('Delete site');
    await answer(0);
    expect(shown()).toEqual([]);
    await done(denied());
    expect(shown()).toEqual(['site was not deleted, because you do not have permission.']);
    // Whether what comes next is done or refused.
    vi.mocked(client.updateField).mockRejectedValueOnce(denied());
    await saveElsewhere();
    expect(shown()).toHaveLength(1);
    expect(shown()[0]).not.toContain('was not deleted');
  });
});

describe.each(['rule', 'quick action', 'automation'] as const)('the form of a %s', kind => {
  it('is kept with what was typed when its deletion was refused or not answered', async () => {
    const {done} = await open(kind);
    await press(kinds[kind].edit);
    const form = () => container.querySelector(`[aria-labelledby="${kinds[kind].heading}"] form`);
    const kept = form();
    expect(kept).not.toBeNull();
    for (const reason of [denied(), new ObjectsApiError('conflict', 'records.version_conflict'), new SyntaxError('cut off'), new ObjectsApiError('missing', 'resource.unavailable')]) {
      await press('Delete site');
      await answer(0);
      await done(reason);
      expect(form(), String(reason)).toBe(kept);
    }
    await press('Delete site');
    await answer(0);
    await done();
    expect(form()).toBeNull();
  });
});

describe.each([['rule', 'updateValidationRule'], ['automation', 'updateAutomation']] as const)('switching a %s off or on', (kind, update) => {
  it('takes an older message of a deletion away, also when it fails', async () => {
    const {client, done} = await open(kind);
    for (const works of [false, true]) {
      await press('Delete site');
      await answer(0);
      await done(denied());
      const spy = vi.spyOn(client, update);
      if (works) spy.mockResolvedValueOnce({} as never); else spy.mockRejectedValueOnce(denied());
      await act(async () => { container.querySelector<HTMLInputElement>('input[aria-label="site is active"]')!.click(); });
      await settle();
      expect(shown(), String(works)).toHaveLength(1);
      expect(shown()[0]).not.toContain('was not deleted');
    }
  });
});

describe('a section that comes back with what came of a deletion', () => {
  it('shows it still, without taking the member there again', async () => {
    const brought = vi.spyOn(Element.prototype, 'scrollIntoView').mockImplementation(() => undefined);
    const deletion: SectionDelete<{name: string}> = {...idleDelete('rule'), outcome: {message: 'site was not deleted.', deleted: null}, unseen: {current: true}};
    const ready = {status: 'ready'};
    const Section = () => <>{useSectionOutcome(deletion, ready, () => undefined).notice}</>;
    await act(async () => { root.render(<Section />); });
    await vi.waitFor(() => { expect(brought).toHaveBeenCalledTimes(1); }, {timeout: 5_000});
    await act(async () => { root.render(null); });
    await act(async () => { root.render(<Section />); });
    await settle();
    expect(shown()).toEqual(['site was not deleted.']);
    expect(brought).toHaveBeenCalledTimes(1);
  });
});
