import {useEffect, useId, useRef} from 'react';
import {useT} from '../i18n';

/**
 * Over the whole app while the phone's files are locked: the pages stay
 * mounted behind it with what was typed in them, and nothing of them can be
 * read or reached, their own dialogs included. A native modal dialog, so
 * the browser keeps everything else out of reach and gives focus back.
 */
export function FilesLocked() {
  const t = useT();
  const titleId = useId();
  const ref = useRef<HTMLDialogElement>(null);
  const show = () => { if (ref.current && !ref.current.open) ref.current.showModal(); };
  useEffect(() => {
    const dialog = ref.current;
    show();
    return () => dialog?.close();
  }, []);
  // Only the unlocked files end it, not Escape.
  return <dialog ref={ref} className="files-locked" aria-labelledby={titleId} onCancel={event => event.preventDefault()} onClose={show}>
    <h2 id={titleId}>{t('shell.files_locked.title')}</h2>
    <p role="status">{t('shell.files_locked.body')}</p>
  </dialog>;
}
