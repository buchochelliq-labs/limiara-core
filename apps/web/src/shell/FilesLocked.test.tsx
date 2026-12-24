// @vitest-environment happy-dom
import {act, useEffect} from 'react';
import {createRoot} from 'react-dom/client';
import {expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {FilesLocked} from './FilesLocked';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

it('keeps keys from a page that listens at the window itself, for as long as the files are locked', () => {
  const heard = vi.fn();
  function Page() {
    useEffect(() => {
      window.addEventListener('keydown', heard, true);
      return () => window.removeEventListener('keydown', heard, true);
    }, []);
    return null;
  }
  const container = document.createElement('div');
  document.body.append(container);
  const root = createRoot(container);
  const show = (locked: boolean) => act(() => root.render(<LanguageProvider preferred={['en-GB']}><FilesLocked locked={locked}><Page /></FilesLocked></LanguageProvider>));
  const press = () => act(() => { document.body.dispatchEvent(new KeyboardEvent('keydown', {key: 'k', bubbles: true})); });
  show(true);
  press();
  expect(heard).not.toHaveBeenCalled();
  show(false);
  press();
  expect(heard).toHaveBeenCalledTimes(1);
  act(() => root.unmount());
  container.remove();
});
