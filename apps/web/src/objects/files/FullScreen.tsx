import {CaretLeft} from '@phosphor-icons/react';
import {useContext, useEffect, useLayoutEffect, useRef, type ReactNode} from 'react';
import {FilesLockedContext} from '../../shell/FilesLocked';

/** The history entry of a screen that has just gone, to be taken back unless it comes again at once. */
let leaving: number | undefined;

/**
 * One thing over the whole screen: a photo, or the space to sign. A native
 * modal dialog, so the page behind it cannot be reached. Escape and Back
 * leave it as its own way back does, and the focus returns to where it was.
 * While the phone's files are locked it waits under their cover.
 */
export function FullScreen({name, back, onBack, position, dark = false, children}: {
  /** What a screen reader calls it. */
  name: string;
  /** Where its way back goes. */
  back: ReactNode;
  onBack: () => void;
  position?: ReactNode;
  dark?: boolean;
  children: ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const covered = useContext(FilesLockedContext);
  const leave = useRef(onBack);
  useEffect(() => { leave.current = onBack; });

  // Closed before React takes it out of the page: only then does the browser free the rest of the page.
  useLayoutEffect(() => {
    if (covered) return;
    const element = dialog.current;
    if (element && !element.open) element.showModal();
  }, [covered]);
  useLayoutEffect(() => {
    const element = dialog.current;
    const opener = document.activeElement;
    const overflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    return () => {
      document.body.style.overflow = overflow;
      element?.close();
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, []);

  // An entry of its own at the same address, so that Back leaves the screen and not the page.
  useEffect(() => {
    if (leaving === undefined) window.history.pushState({fullScreen: true}, '');
    window.clearTimeout(leaving);
    leaving = undefined;
    const own = () => (window.history.state as {fullScreen?: unknown} | null)?.fullScreen === true;
    // A question over it has an entry too: coming back from that one leaves nothing.
    const gone = () => { if (!own()) leave.current(); };
    window.addEventListener('popstate', gone);
    return () => {
      window.removeEventListener('popstate', gone);
      leaving = window.setTimeout(() => {
        leaving = undefined;
        if (own()) window.history.back();
      });
    };
  }, []);

  return <dialog ref={dialog} className={dark ? 'file-screen file-screen--dark' : 'file-screen'} aria-label={name}
    onCancel={event => { event.preventDefault(); if (event.target === event.currentTarget) onBack(); }}>
    <div className="file-screen__top">
      <button type="button" className="file-screen__back" onClick={onBack}><CaretLeft aria-hidden="true" weight="bold" /><span>{back}</span></button>
      {position && <p className="file-screen__position">{position}</p>}
    </div>
    <div className="file-screen__body">{children}</div>
  </dialog>;
}
