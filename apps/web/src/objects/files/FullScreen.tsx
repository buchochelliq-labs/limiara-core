import {CaretLeft} from '@phosphor-icons/react';
import {useContext, useEffect, useLayoutEffect, useRef, type ReactNode, type RefObject} from 'react';
import {FilesLockedContext} from '../../shell/FilesLocked';

/** The history entry of a screen that has just gone, to be taken back unless it comes again at once. */
let leaving: number | undefined;

/**
 * One thing over the whole screen: a photo, or the space to sign. A native
 * modal dialog, so the page behind it cannot be reached. Escape and Back
 * leave it as its own way back does, and the focus returns to `opener`, or to
 * `home` when that has gone meanwhile.
 * While the phone's files are locked it waits under their cover.
 */
export function FullScreen({name, back, onBack, position, dark = false, opener, home, children}: {
  /** What a screen reader calls it. */
  name: string;
  /** Where its way back goes. */
  back: ReactNode;
  /** It may stay, as while something is being saved: Back then leaves it the next time. */
  onBack: () => void;
  /** Said again when it changes. */
  position?: ReactNode;
  dark?: boolean;
  opener: Element | null;
  home: RefObject<HTMLElement | null>;
  children: ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const covered = useContext(FilesLockedContext);
  const leave = useRef(onBack);
  const after = useRef({opener, home});
  useEffect(() => { leave.current = onBack; });

  // Closed before React takes it out of the page: only then does the browser free the rest of the page.
  useLayoutEffect(() => {
    if (covered) return;
    const element = dialog.current;
    if (element && !element.open) element.showModal();
  }, [covered]);
  useLayoutEffect(() => {
    const element = dialog.current;
    const {opener: from, home: otherwise} = after.current;
    const overflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    return () => {
      document.body.style.overflow = overflow;
      element?.close();
      if (from instanceof HTMLElement && from.isConnected) from.focus(); else otherwise.current?.focus();
    };
  }, []);

  // An entry of its own at the same address, so that Back leaves the screen and not the page.
  // It has a number: after a reload or Forward an earlier screen's may lie under it, and Back to that one leaves too.
  useEffect(() => {
    const state = () => window.history.state as {fullScreen?: unknown; question?: unknown} | null;
    // Here again at once: the entry is this one's still.
    const again = leaving === undefined ? undefined : state()?.fullScreen;
    const mine = {fullScreen: again ?? Math.random()};
    const own = () => state()?.fullScreen === mine.fullScreen;
    const enter = () => window.history.pushState(mine, '');
    // The question that led here has just gone, and its entry with it: this one takes its place.
    if (state()?.question === true) window.history.replaceState(mine, '');
    else if (!own()) enter();
    window.clearTimeout(leaving);
    leaving = undefined;
    const address = window.location.href;
    // Back used the entry up, and the screen may have to stay: it has another until it goes.
    const gone = () => {
      if (own()) return;
      if (window.location.href === address) enter();
      leave.current();
    };
    window.addEventListener('popstate', gone);
    return () => {
      window.removeEventListener('popstate', gone);
      leaving = window.setTimeout(() => {
        leaving = undefined;
        const takeBack = () => { if (own()) window.history.back(); };
        // The question that closed it takes its own entry back first.
        if (state()?.question === true) window.addEventListener('popstate', takeBack, {once: true}); else takeBack();
      });
    };
  }, []);

  return <dialog ref={dialog} className={dark ? 'file-screen file-screen--dark' : 'file-screen'} aria-label={name}
    onCancel={event => { event.preventDefault(); if (event.target === event.currentTarget) onBack(); }}>
    <div className="file-screen__top">
      <button type="button" className="file-screen__back" onClick={onBack}><CaretLeft aria-hidden="true" weight="bold" /><span>{back}</span></button>
      {position && <p className="file-screen__position" aria-live="polite">{position}</p>}
    </div>
    <div className="file-screen__body">{children}</div>
  </dialog>;
}
