import {useCallback, useContext, useId, useLayoutEffect, useRef, useState, type RefObject} from 'react';
import {Alert, Button, TextField} from '../../components/ui';
import {quote, useT} from '../../i18n';
import type {MessageId} from '../../i18n/messages';
import {FilesLockedContext} from '../../shell/FilesLocked';
import {Question} from '../Question';
import {FILE_TEXT_MAX} from './client';
import {FullScreen} from './FullScreen';
import {draw, fit, isMark, pictureOf, type Size, type Stroke} from './strokes';

/**
 * Where a person signs: what they sign, the space for it and their name.
 * The strokes are in this page's memory while it is open, and nowhere else;
 * only a picture of them is sent. Leaving asks first when that would lose
 * strokes or a name.
 */
export function SignScreen({label, back, title, date, about, suggestedName = '', opener, home, onSave, onClose}: {
  /** The field's label. */
  label: string;
  back: string;
  /** What is signed: the record's name, its date and what it says was done. */
  title: string;
  date?: string;
  about?: string;
  suggestedName?: string;
  /** What opened it, and where the focus goes when that has gone. */
  opener: Element | null;
  home: RefObject<HTMLElement | null>;
  /** Answers why it failed, or null. */
  onSave: (image: string, signer: string) => Promise<MessageId | null>;
  onClose: () => void;
}) {
  const t = useT();
  const hintId = useId();
  const canvas = useRef<HTMLCanvasElement>(null);
  const size = useRef<Size>({width: 0, height: 0});
  const strokes = useRef<Stroke[]>([]);
  const pen = useRef<number | null>(null);
  const [signed, setSigned] = useState(false);
  const [name, setName] = useState(suggestedName);
  const [saving, setSaving] = useState(false);
  const sending = useRef(false);
  const [refused, setRefused] = useState<MessageId | null>(null);
  const covered = useContext(FilesLockedContext);
  const [asking, setAsking] = useState<{opener: Element | null} | null>(null);

  const redraw = useCallback(() => { if (canvas.current) draw(canvas.current, strokes.current, size.current); }, []);
  // The phone turned: the same signature in the new space.
  useLayoutEffect(() => {
    const element = canvas.current;
    if (!element) return;
    const measure = () => {
      const next = {width: element.clientWidth, height: element.clientHeight};
      if (next.width === size.current.width && next.height === size.current.height) return;
      strokes.current = fit(strokes.current, size.current, next);
      size.current = next;
      redraw();
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => { observer.disconnect(); strokes.current = []; };
  }, [redraw]);

  const point = (event: {clientX: number; clientY: number}) => {
    const box = canvas.current?.getBoundingClientRect();
    return {x: event.clientX - (box?.left ?? 0), y: event.clientY - (box?.top ?? 0)};
  };
  const down = (event: React.PointerEvent<HTMLCanvasElement>) => {
    // One finger signs; a palm beside it draws nothing.
    if (sending.current || pen.current !== null || (event.pointerType === 'mouse' && event.button !== 0)) return;
    pen.current = event.pointerId;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    strokes.current.push([point(event)]);
    redraw();
  };
  const move = (event: React.PointerEvent) => {
    if (pen.current !== event.pointerId) return;
    const all = event.nativeEvent.getCoalescedEvents?.() ?? [];
    strokes.current.at(-1)?.push(...(all.length > 0 ? all : [event.nativeEvent]).map(point));
    redraw();
  };
  const up = (event: React.PointerEvent) => {
    if (pen.current !== event.pointerId) return;
    pen.current = null;
    setSigned(isMark(strokes.current));
    setRefused(null);
  };
  const clear = () => {
    if (sending.current) return;
    strokes.current = [];
    pen.current = null;
    setSigned(false);
    setRefused(null);
    redraw();
  };
  const ready = signed && name.trim() !== '';
  const save = async () => {
    if (!ready || sending.current || !canvas.current) return;
    const image = pictureOf(canvas.current);
    if (!image) { setRefused('files.problem.other'); return; }
    sending.current = true;
    setSaving(true);
    setRefused(null);
    const why = await onSave(image, name.trim());
    sending.current = false;
    setSaving(false);
    setRefused(why);
  };

  const leave = () => {
    if (sending.current) return;
    const begun = strokes.current.length > 0 || name.trim() !== suggestedName.trim();
    // Under the cover of a locked phone nothing can be asked.
    if (begun && !covered) setAsking({opener: document.activeElement}); else onClose();
  };

  return <>
    {/* First, so that when both go the focus ends where the screen sends it. */}
    {asking && <Question title={t('files.sign.leave_title')} confirm={t('files.sign.leave_confirm')} cancel={t('files.sign.leave_stay')} opener={asking.opener} onCancel={() => setAsking(null)} onConfirm={onClose}>
      <p>{t('files.sign.leave_body')}</p>
    </Question>}
    <FullScreen opener={opener} home={home} name={label} back={back} onBack={leave}>
      {/* Return in the name puts the keyboard away; only the button saves. */}
      <form className="sign-screen" onSubmit={event => { event.preventDefault(); if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); }}>
        <h2>{label}</h2>
        <p>{quote(title)}{date && <> · {date}</>}</p>
        {about && <p className="sign-screen__about">{about}</p>}
        <div className="signature-pad">
          <canvas ref={canvas} className="signature-pad__canvas" role="img" aria-label={t(signed ? 'files.sign.area_signed' : 'files.sign.area_empty')} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up} />
          <span className="signature-pad__line" aria-hidden="true" />
          <span className="signature-pad__hint" aria-hidden="true">{t('files.sign.hint')}</span>
        </div>
        <TextField label={t('files.sign.name')} value={name} maxLength={FILE_TEXT_MAX} autoComplete="off" onChange={event => { setRefused(null); setName(event.target.value); }} />
        {refused && <Alert variant="danger" title={t('files.sign.failed')}><p>{t(refused)}</p></Alert>}
        {!ready && <p id={hintId} className="sign-screen__next">{t('files.sign.what_next')}</p>}
        <div className="file-actions">
          <Button type="button" variant="secondary" aria-disabled={saving || undefined} onClick={clear}>{t('files.sign.clear')}</Button>
          <Button type="button" onClick={() => void save()} disabled={!ready} aria-disabled={saving || undefined} aria-busy={saving || undefined} aria-describedby={ready ? undefined : hintId}>{t('files.sign.save')}</Button>
        </div>
      </form>
    </FullScreen>
  </>;
}
