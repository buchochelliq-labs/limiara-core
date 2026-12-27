import {useContext, useEffect, useId, useLayoutEffect, useRef, useState, type MouseEvent, type ReactNode} from 'react';
import {Button} from '../components/ui';
import {useT} from '../i18n';
import {FilesLockedContext} from '../shell/FilesLocked';
import {holdSecondPress, SECOND_PRESS_MS} from './secondPress';

/** The history entry of a question that has just gone, to be taken back unless it comes again at once. */
let leaving: number | undefined;
/** That entry is being taken back. */
let stepping = false;
const waiting = new Set<() => void>();
/** How long the browser may take over it. */
const STEP_MS = 500;

function leave() {
  leaving = undefined;
  if ((window.history.state as {question?: unknown} | null)?.question !== true) { gone(); return; }
  stepping = true;
  const stepped = () => {
    // The page itself may have gone meanwhile, and nothing waits then.
    if (typeof window === 'undefined') return;
    window.clearTimeout(late);
    window.removeEventListener('popstate', stepped);
    // The browser scrolls with the step, or in the frame after it.
    requestAnimationFrame(() => requestAnimationFrame(gone));
  };
  const late = window.setTimeout(stepped, STEP_MS);
  window.addEventListener('popstate', stepped);
  window.history.back();
}
function gone() {
  stepping = false;
  const runs = [...waiting];
  waiting.clear();
  for (const run of runs) run();
}

/**
 * Runs `run` once the last question has gone from the history too, or at once
 * when none is going: with that step the browser scrolls to where the page was
 * when it asked, and would undo any scrolling before. Returns how to call it off.
 */
export function afterQuestion(run: () => void): () => void {
  if (leaving === undefined && !stepping) run(); else waiting.add(run);
  return () => { waiting.delete(run); };
}

/**
 * Asks before something that cannot be undone: a sheet from the bottom of a
 * phone, a dialog elsewhere. Cancel has the focus, and so have Escape, Back
 * and a tap beside it the meaning of Cancel. The focus then returns to
 * `opener`. A native modal dialog, so the page behind it cannot be reached.
 * While the phone's files are locked it does not open, and the answer is no;
 * one that was open waits under their cover.
 */
export function Question({title, confirm, cancel, opener, onConfirm, onCancel, children}: {
  title: ReactNode;
  /** The act and how much of it. */
  confirm: string;
  /** What not doing it is called, when that says more than "Cancel". */
  cancel?: string;
  opener: Element | null;
  onConfirm: () => void;
  onCancel: () => void;
  children: ReactNode;
}) {
  const t = useT();
  const titleId = useId();
  const bodyId = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const answers = useRef<HTMLDivElement>(null);
  const since = useRef(0);
  const answered = useRef(false);
  const covered = useContext(FilesLockedContext);
  /** Whether what it says is longer than its place, for the keyboard to scroll. */
  const [scrolls, setScrolls] = useState(false);
  const no = useRef(onCancel);
  useEffect(() => { no.current = onCancel; });
  // Only the first counts: a no and a yes may come before the question is gone.
  const answer = (say: () => void) => { if (answered.current) return; answered.current = true; say(); };
  // Taps count for nothing just after the question appears: the second of two may be on its way.
  const settled = () => performance.now() - since.current >= SECOND_PRESS_MS;
  /** An answer by a press, whose second, if it is a double one, is not for the page behind. */
  const pressed = (event: MouseEvent, say: () => void) => { if (!settled()) return; if (!answered.current) holdSecondPress(event.nativeEvent); answer(say); };

  // Closed before React takes it out of the page: only then does the browser free the rest of the page.
  useLayoutEffect(() => {
    const element = dialog.current;
    if (covered) { no.current(); return; }
    if (element && !element.open) element.showModal();
    answered.current = false;
    since.current = performance.now();
    answers.current?.querySelector<HTMLElement>('button:last-child')?.focus({preventScroll: true});
    const measure = () => setScrolls(body.current !== null && body.current.scrollHeight > body.current.clientHeight);
    measure();
    window.addEventListener('resize', measure);
    const overflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    return () => {
      window.removeEventListener('resize', measure);
      document.body.style.overflow = overflow;
      element?.close();
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
    // Only the lock at the moment it would open: a later one covers it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [opener]);

  // An entry of its own at the same address, so that Back takes away the question and not the page.
  useEffect(() => {
    if (leaving === undefined) window.history.pushState({question: true}, '');
    window.clearTimeout(leaving);
    leaving = undefined;
    const back = () => answer(() => no.current());
    window.addEventListener('popstate', back);
    return () => {
      window.removeEventListener('popstate', back);
      leaving = window.setTimeout(leave);
    };
  }, []);

  return <dialog ref={dialog} role="alertdialog" className="ui-question" aria-labelledby={titleId} aria-describedby={bodyId}
    onCancel={event => { event.preventDefault(); answer(onCancel); }} onClose={() => { if (!dialog.current?.open) answer(onCancel); }}
    // Nor does such a tap take the focus from Cancel.
    onMouseDown={event => { if (!settled()) event.preventDefault(); }}
    onClick={event => { if (event.target === event.currentTarget) pressed(event, onCancel); }}>
    <div className="ui-question__panel">
      <h2 id={titleId}>{title}</h2>
      <div ref={body} id={bodyId} className="ui-question__body" tabIndex={scrolls ? 0 : undefined}>{children}</div>
      <div ref={answers} className="ui-question__answers">
        <Button type="button" variant="danger" onClick={event => pressed(event, onConfirm)}>{confirm}</Button>
        <Button type="button" variant="secondary" onClick={event => pressed(event, onCancel)}>{cancel ?? t('common.cancel')}</Button>
      </div>
    </div>
  </dialog>;
}
