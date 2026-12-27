// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot} from 'react-dom/client';
import {expect, it, vi} from 'vitest';
import {createFixtureObjectsClient} from '../objects/api';
import {createFilesClient} from '../objects/files/client';
// Loaded here, so that the test does not wait for the shell's lazy import of it.
import '../objects/files/RefusedImages';
import {AppShell} from './AppShell';
import {shellFixture} from './data';
import type {ShellViewModel} from './types';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;
vi.mock('../objects/files/client', async original => ({...await original<typeof import('../objects/files/client')>(), createFilesClient: vi.fn()}));

it('names the record of a lost photo in the app as it starts, which hands the shell no client', async () => {
  const page = await createFixtureObjectsClient().listRecords('custom:project', {limit: 1});
  const record = page.records[0];
  const lost = {file: '0197a5b0-0000-7000-8000-000000000003', object: 'custom:project', record: record.id, field: 'custom:photos', kind: 'photo' as const, at: '2026-12-24T11:42:00Z', code: 'files.storage_failed'};
  vi.mocked(createFilesClient).mockReturnValue({onTheirWay: async () => ({waiting: [], refused: [lost]})} as unknown as ReturnType<typeof createFilesClient>);
  const base = shellFixture('ready');
  const model = {...base, workspaces: base.workspaces.map(item => ({...item, mode: 'local'}))} as ShellViewModel;
  const container = document.createElement('div');
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => { root.render(<AppShell model={model} route="/" onNavigate={() => undefined} onWorkspaceChange={() => undefined} onRetry={() => undefined} />); });
  await vi.waitFor(async () => {
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
    expect(container.querySelector('.refused-images')?.textContent).toContain(record.name);
  }, {timeout: 3000});
  act(() => root.unmount());
  container.remove();
});
