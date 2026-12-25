// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type ValidationRule} from '../objects/api';
import {AppShell} from './AppShell';
import {shellFixture} from './data';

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
afterEach(() => { act(() => root.unmount()); container.remove(); window.localStorage.clear(); vi.restoreAllMocks(); });

const base = shellFixture('ready');
const settle = () => act(async () => { for (let turn = 0; turn < 8; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
const text = () => (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
const remove = () => [...container.querySelectorAll('button')].find(item => (item.getAttribute('aria-label') ?? '').replace(/[\u2066-\u2069]/g, '') === 'Delete site');
const rule: ValidationRule = {name: 'site', description: null, condition: 'TRUE', message: 'No', errorField: null, active: true, version: 1};

/** The same object's page, in one workspace or another. */
async function show(workspace: string) {
  const client = createFixtureObjectsClient();
  let finish: (error: unknown) => void = () => undefined;
  vi.spyOn(client, 'validationRules').mockImplementation(async () => [{...rule}]);
  vi.spyOn(client, 'deleteValidationRule').mockImplementation(() => new Promise((_, reject) => { finish = reject; }));
  await act(async () => { root.render(<AppShell model={{...base, activeWorkspaceId: workspace, workspaces: [{...base.workspaces[0]!, id: workspace}]}} route="/settings/objects/custom%3Aproject" onNavigate={() => undefined} onWorkspaceChange={() => undefined} onRetry={() => undefined} objectsClient={client} />); });
  await vi.waitFor(async () => { await settle(); if (!remove()) throw new Error('not yet'); });
  return {finish: async () => { await act(async () => { finish(new ObjectsApiError('denied', 'auth.permission_denied')); }); await settle(); }};
}
async function confirm() {
  await act(async () => { remove()!.click(); });
  clock += 1000;
  await act(async () => { container.querySelector<HTMLElement>('.ui-question__answers button')!.click(); });
  await settle();
}

describe('the Object Manager in another workspace', () => {
  it('does not show what came of a deletion in the last one, done or still under way', async () => {
    const said = 'site was not deleted';
    const first = await show('w-one');
    await confirm();
    await first.finish();
    expect(text()).toContain(said);
    const second = await show('w-two');
    expect(text()).not.toContain(said);
    await confirm();
    await show('w-three');
    await second.finish();
    expect(text()).not.toContain(said);
  });
});
