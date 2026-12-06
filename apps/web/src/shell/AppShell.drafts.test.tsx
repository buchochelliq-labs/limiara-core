// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, describe, expect, it} from 'vitest';
import {createFixtureObjectsClient} from '../objects/api';
import {AppShell} from './AppShell';
import {shellFixture} from './data';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const noop = () => undefined;
let root: Root | undefined;
let container: HTMLDivElement | undefined;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = undefined;
  container = undefined;
});

describe('drafts in a workspace with no features yet', () => {
  it('starts the draft runtime, so forms opened there keep drafts', async () => {
    // Objects left out of navigation still open; their forms need the runtime.
    const model = {...shellFixture('empty'), drafts: {store: 'browser' as const, expiryDays: 7, maxDrafts: 50, maxBytes: 1_000_000}};
    container = document.createElement('div');
    document.body.append(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<AppShell model={model} route="/drafts" onNavigate={noop} onWorkspaceChange={noop} onRetry={noop} objectsClient={createFixtureObjectsClient()} />);
    });
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
    expect(container.textContent).not.toContain('Drafts are not kept here');
  });
});
