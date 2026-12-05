// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {AppShell} from './AppShell';
import {shellFixture} from './data';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const noop = () => undefined;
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

function engineModel() {
  const model = shellFixture('ready');
  return {
    ...model,
    navigation: model.navigation.map(item =>
      item.id === 'contacts' ? {...item, route: '/o/platform.contacts:person'}
        : item.id === 'contacts-organisations' ? {...item, route: '/o/platform.contacts:organisation'}
          : item),
  };
}

describe('a workspace whose People open the engine pages', () => {
  it('sends a saved Contacts link to the same record, replacing the history entry', () => {
    const onNavigate = vi.fn();
    act(() => root.render(<AppShell model={engineModel()} route="/contacts/people/per000000000001ejq" onNavigate={onNavigate} onWorkspaceChange={noop} onRetry={noop} />));
    expect(onNavigate).toHaveBeenCalledWith('/o/platform.contacts:person/per000000000001ejq', {replace: true});
    // The Contacts page is not drawn on the way.
    expect(container.querySelector('[aria-busy="true"]')).not.toBeNull();
    expect(container.textContent).not.toContain('Add person');
  });

  it('points People at the generic object pages', () => {
    const onNavigate = vi.fn();
    act(() => root.render(<AppShell model={engineModel()} route="/" onNavigate={onNavigate} onWorkspaceChange={noop} onRetry={noop} />));
    expect(container.querySelector('a[href="/o/platform.contacts:person"]')).not.toBeNull();
    expect(container.querySelector('a[href="/contacts"]')).toBeNull();
    expect(onNavigate).not.toHaveBeenCalled();
  });

  it('leaves Contacts links alone while Contacts pages serve the workspace', async () => {
    const onNavigate = vi.fn();
    // The Contacts page loads its record; let it settle.
    await act(async () => root.render(<AppShell model={shellFixture('ready')} route="/contacts/people/per000000000001ejq" onNavigate={onNavigate} onWorkspaceChange={noop} onRetry={noop} />));
    expect(onNavigate).not.toHaveBeenCalled();
    expect(container.querySelector('[aria-busy="true"]')).toBeNull();
  });
});
