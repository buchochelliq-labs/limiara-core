import {createContext, useEffect, useId, useLayoutEffect, useRef, type ReactNode} from 'react';
import {useT} from '../i18n';

/**
 * Whether the cover is over the app. The browser puts the modal dialog that
 * opened last on top, so a page opens none of its own until the cover goes.
 */
export const FilesLockedContext = createContext(false);

/**
 * Over the whole app while the phone's files are locked: the pages stay
 * mounted behind it with what was typed in them, and nothing of them can be
 * read or reached, their own dialogs included. A native modal dialog, so
 * the browser keeps everything else out of reach and gives focus back.
 *
 * It listens at the window before any page does: while it covers them, no
 * page hears a key. The browser's own keys still work, except Escape, which
 * would close it.
 */
export function FilesLocked({locked, children}: {locked: boolean; children: ReactNode}) {
  // The keys first: the effects of what is rendered later run later.
  return <FilesLockedContext.Provider value={locked}><Keys locked={locked} />{locked ? <Cover /> : null}{children}</FilesLockedContext.Provider>;
}

function Keys({locked}: {locked: boolean}) {
  const covering = useRef(locked);
  covering.current = locked;
  useEffect(() => {
    const stop = (event: KeyboardEvent) => {
      if (!covering.current) return;
      event.stopImmediatePropagation();
      if (event.key === 'Escape') event.preventDefault();
    };
    const types = ['keydown', 'keypress', 'keyup'] as const;
    for (const type of types) window.addEventListener(type, stop, true);
    return () => { for (const type of types) window.removeEventListener(type, stop, true); };
  }, []);
  return null;
}

function Cover() {
  const t = useT();
  const titleId = useId();
  const ref = useRef<HTMLDialogElement>(null);
  const over = useRef(false);
  const show = () => { if (!over.current && ref.current && !ref.current.open) ref.current.showModal(); };
  // Closed before React takes it out of the page: only then does the browser give focus back.
  useLayoutEffect(() => {
    const dialog = ref.current;
    over.current = false;
    show();
    return () => { over.current = true; dialog?.close(); };
  }, []);
  // Only the unlocked files end it, not Escape.
  return <dialog ref={ref} className="files-locked" aria-labelledby={titleId} onCancel={event => event.preventDefault()} onClose={show}>
    <h2 id={titleId}>{t('shell.files_locked.title')}</h2>
    <p role="status">{t('shell.files_locked.body')}</p>
  </dialog>;
}
