import {CaretLeft, CaretRight, ImageBroken} from '@phosphor-icons/react';
import {useEffect, useRef, useState, type RefObject} from 'react';
import {Alert, Button, TextField} from '../../components/ui';
import {useT} from '../../i18n';
import type {MessageId} from '../../i18n/messages';
import {FILE_TEXT_MAX, type FilePlace, type FilesClient, type Photo} from './client';
import {FileImage} from './FileImage';
import {FullScreen} from './FullScreen';
import {photoName} from './names';
import {isDamage} from './problems';
import {useSettled} from './taps';

/** How far a finger goes sideways before it is a swipe. */
const SWIPE = 48;

/**
 * One photo of a record over the whole screen: the ones beside it by a swipe
 * or by its buttons, its caption and its removal. The caption is saved on
 * Done, on leaving and on going to another photo.
 */
export function PhotoViewer({files, place, photos, start, opener, home, label, back, canEdit, onCaption, onRemove, onClose}: {
  files: FilesClient;
  place: FilePlace;
  photos: Photo[];
  start: string;
  /** What opened it, and where the focus goes when that has gone. */
  opener: Element | null;
  home: RefObject<HTMLElement | null>;
  /** The field's label. */
  label: string;
  back: string;
  canEdit: boolean;
  /** Each answers why it failed, or null. */
  onCaption: (photo: Photo, caption: string | null) => Promise<MessageId | null>;
  onRemove: (photo: Photo) => Promise<MessageId | null>;
  onClose: () => void;
}) {
  const t = useT();
  const [at, setAt] = useState(() => Math.max(0, photos.findIndex(photo => photo.id === start)));
  // One less after a removal: the photo that took its place, or the last.
  const index = Math.min(at, photos.length - 1);
  const photo = photos[index] as Photo | undefined;
  const [typed, setTyped] = useState<{id: string; text: string} | null>(null);
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  const run = async (act: () => Promise<MessageId | null>) => {
    running.current = true;
    setBusy(true);
    try { return await act(); } finally { running.current = false; setBusy(false); }
  };
  // After a removal the next photo is under the finger: it takes a tap of its own.
  const taps = useSettled();
  const [refused, setRefused] = useState<{what: 'caption' | 'remove'; why: MessageId; then: () => void} | null>(null);
  const [damaged, setDamaged] = useState<string | null>(null);
  const touch = useRef<{x: number; y: number} | null>(null);
  useEffect(() => { if (!photo) onClose(); }, [photo, onClose]);
  if (!photo) return null;

  const caption = photo.caption ?? '';
  const text = typed?.id === photo.id ? typed.text : caption;
  /**
   * Saves the caption if it was changed, then goes on; if it is refused the
   * member stays, and may leave without it. Nothing more can be typed until
   * then: it would not be in what is saved, and would go with the screen.
   */
  const leave = async (then: () => void) => {
    if (running.current) return;
    if (text.trim() !== caption) {
      const why = await run(() => onCaption(photo, text.trim() || null));
      if (why) { setRefused({what: 'caption', why, then}); return; }
    }
    setRefused(null);
    setTyped(null);
    then();
  };
  const go = (step: number) => {
    const next = index + step;
    if (next >= 0 && next < photos.length) void leave(() => setAt(next));
  };
  const remove = async () => {
    if (running.current || !taps.settled()) return;
    const why = await run(() => onRemove(photo));
    // Still there, and so is what was typed.
    if (why) { setRefused({what: 'remove', why, then: () => setRefused(null)}); return; }
    taps.restart();
    setRefused(null);
    setTyped(null);
    setAt(index);
  };
  const position = {position: index + 1, count: photos.length};
  const name = photoName(t, photo, index, photos.length);
  const swiped = (event: React.TouchEvent) => {
    const from = touch.current;
    touch.current = null;
    const to = event.changedTouches[0];
    if (!from || !to) return;
    const [x, y] = [to.clientX - from.x, to.clientY - from.y];
    if (Math.abs(x) >= SWIPE && Math.abs(x) > 2 * Math.abs(y)) go(x < 0 ? 1 : -1);
  };

  return <FullScreen dark opener={opener} home={home} name={label} back={back} onBack={() => void leave(onClose)} position={t('files.photo.position', position)}>
    <div className="photo-viewer">
      {/* The picture has its name, and its place is said above: here only what is wrong with it. */}
      <p className="sr-only" aria-live="polite">{damaged === photo.id && t.accessibleName('files.photo.damaged_name', {photo: name})}</p>
      <div className="photo-viewer__stage"
        // A second finger pinches: that is no swipe.
        onTouchStart={event => { touch.current = event.touches.length === 1 ? {x: event.touches[0].clientX, y: event.touches[0].clientY} : null; }}
        onTouchEnd={swiped} onTouchCancel={() => { touch.current = null; }}>
        <FileImage key={photo.id} files={files} address={files.address(place, photo.id)} alt={name}
          onProblem={code => setDamaged(code && isDamage(code) ? photo.id : null)}
          instead={code => <p className="file-damaged"><ImageBroken aria-hidden="true" /><span aria-hidden={isDamage(code) || undefined}>{t(isDamage(code) ? 'files.photo.damaged' : 'files.image.failed')}</span></p>} />
        {photos.length > 1 && <>
          <button type="button" className="photo-viewer__step" aria-label={t('files.photos.previous')} aria-disabled={index === 0 || undefined} onClick={() => go(-1)}><CaretLeft aria-hidden="true" weight="bold" /></button>
          <button type="button" className="photo-viewer__step photo-viewer__step--next" aria-label={t('files.photos.next')} aria-disabled={index === photos.length - 1 || undefined} onClick={() => go(1)}><CaretRight aria-hidden="true" weight="bold" /></button>
        </>}
      </div>
      <div className="photo-viewer__about">
        {canEdit
          ? <TextField label={t('files.photos.caption')} value={text} maxLength={FILE_TEXT_MAX} readOnly={busy} onChange={event => { setRefused(null); setTyped({id: photo.id, text: event.target.value}); }} />
          : caption && <p className="photo-viewer__caption">{caption}</p>}
        {refused && <Alert variant="danger" title={t(refused.what === 'caption' ? 'files.photos.caption_failed' : refused.why)}>
          {refused.what === 'caption' && <p>{t(refused.why)}</p>}
          {refused.what === 'caption' && <Button variant="secondary" size="small" onClick={() => { setTyped(null); setRefused(null); refused.then(); }}>{t('files.photos.leave_caption')}</Button>}
        </Alert>}
        <div className="file-actions">
          {canEdit && <Button variant="secondary" aria-disabled={busy || undefined} aria-label={t.accessibleName('files.photos.remove_name', position)} onClick={() => void remove()}>{t('files.photos.remove')}</Button>}
          <Button aria-disabled={busy || undefined} aria-busy={busy || undefined} onClick={() => void leave(onClose)}>{t('common.done')}</Button>
        </div>
      </div>
    </div>
  </FullScreen>;
}
