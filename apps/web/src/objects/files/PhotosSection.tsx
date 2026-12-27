import {CaretDown, ImageBroken} from '@phosphor-icons/react';
import {useCallback, useContext, useEffect, useId, useLayoutEffect, useRef, useState, type RefObject} from 'react';
import {Alert, Button} from '../../components/ui';
import {quote, useT} from '../../i18n';
import type {MessageId} from '../../i18n/messages';
import {FilesLockedContext} from '../../shell/FilesLocked';
import type {ObjectField, ObjectRecord, ObjectsClient} from '../api';
import {Question} from '../Question';
import {FileProblem, photosOf, type FilePlace, type FilesClient, type Offered, type Photo, type RemovedFile} from './client';
import {FileImage} from './FileImage';
import {dayText, photoName, removedPhotoName} from './names';
import {PhotoViewer} from './PhotoViewer';
import {isDamage, problemText, refusalText} from './problems';
import {removePhoto, saveCaption} from './save';
import {useFocusHome, useSettled} from './taps';
import {filesChanged, hear, toldHere, useOnTheirWay} from './useOnTheirWay';

export type FileSectionProps = {
  files: FilesClient;
  client: ObjectsClient;
  /** The object's API name and what one of its records is called. */
  object: {apiName: string; label: string};
  record: ObjectRecord;
  field: ObjectField;
  canEdit: boolean;
  /** A save that answered the record. */
  onSaved: (record: ObjectRecord) => void;
  /** The app changed the record itself: read it again. */
  onChanged: () => Promise<ObjectRecord | null>;
};

type Said = {id: MessageId; count?: number};
const nothing: Offered = {camera: false, library: false};

/** The photos a record's field holds: adding, seeing, captioning, removing and putting them back (ADR 0055 §7). */
export function PhotosSection({files, client, object, record, field, canEdit, onSaved, onChanged}: FileSectionProps) {
  const t = useT();
  const headingId = useId();
  const heading = useRef<HTMLHeadingElement>(null);
  const covered = useContext(FilesLockedContext);
  const place: FilePlace = {object: object.apiName, record: record.id, field: field.apiName};
  const photos = photosOf(record.values[field.apiName]);
  const [offered, setOffered] = useState(nothing);
  const [adding, setAdding] = useState<'camera' | 'library' | null>(null);
  /** Ends the wait for photos being added: from then on the notice tells what is lost. */
  const waits = useRef<(() => void) | null>(null);
  const [said, setSaid] = useState<Said | null>(null);
  /** Why photos were not added, for each of them. */
  const [problems, setProblems] = useState<MessageId[]>([]);
  /** Why the camera or the picker did nothing at all. */
  const [refused, setRefused] = useState<MessageId | null>(null);
  const [open, setOpen] = useState<{photo: string; opener: Element} | null>(null);
  const waiting = useOnTheirWay(files).waiting.filter(file => file.object === place.object && file.record === place.record && file.field === place.field).length;

  useEffect(() => {
    if (!canEdit || covered) return;
    const controller = new AbortController();
    void files.offered(controller.signal).then(value => { if (!controller.signal.aborted) setOffered(value); });
    return () => controller.abort();
  }, [files, canEdit, covered]);

  // One that waited is saved, or was refused, which the app says itself.
  const before = useRef(0);
  const changed = useRef(onChanged);
  useEffect(() => { changed.current = onChanged; });
  useEffect(() => {
    if (waiting < before.current) void changed.current();
    before.current = waiting;
  }, [waiting]);

  // Gone before the answer came: the member hears of a lost photo wherever they are.
  useEffect(() => () => {
    if (!waits.current) return;
    waits.current();
    waits.current = null;
    filesChanged();
  }, []);

  const add = async (from: 'camera' | 'library') => {
    if (waits.current) return;
    const over = hear(place);
    waits.current = over;
    setAdding(from);
    setSaid(null);
    setProblems([]);
    setRefused(null);
    try {
      const {added, kept, problems: lost} = await files.add(place, from);
      if (waits.current !== over) { filesChanged(); return; }
      toldHere(files, lost.map(one => one.file));
      setProblems(lost.map(one => problemText(one.code)));
      if (added > 0) { await onChanged(); setSaid({id: 'files.photos.added', count: added}); }
      if (kept > 0) filesChanged();
    } catch (reason) {
      setRefused(refusalText(reason));
      if (reason instanceof FileProblem && reason.kept) filesChanged();
    } finally {
      if (waits.current === over) {
        over();
        waits.current = null;
        setAdding(null);
        filesChanged();
      }
    }
  };
  const close = useCallback(() => setOpen(null), []);
  const attempt = async (act: () => Promise<ObjectRecord>, done: MessageId): Promise<MessageId | null> => {
    try {
      onSaved(await act());
      setSaid({id: done});
      return null;
    } catch (reason) {
      return refusalText(reason);
    }
  };
  const lost = problems.length;
  const reasons = [...new Set(problems)];

  return <section className="object-section file-section" aria-labelledby={headingId}>
    <h2 ref={heading} id={headingId} tabIndex={-1}>{field.label}{photos.length > 0 && <> <span className="file-section__count">{t.intl.formatNumber(photos.length)}</span></>}</h2>
    {photos.length === 0 && <p className="object-value--empty">{t('files.photos.empty')}</p>}
    {photos.length > 0 && <ul className="photo-grid" aria-labelledby={headingId}>
      {photos.map((photo, index) => <PhotoTile key={photo.id} files={files} place={place} photo={photo} name={photoName(t, photo, index, photos.length)} onOpen={opener => setOpen({photo: photo.id, opener})} />)}
    </ul>}
    <div className="file-section__said" role="status">
      {adding && <p>{t('files.photos.adding')}</p>}
      {waiting > 0 && <p>{t('files.photos.waiting', {count: waiting})}</p>}
      {said && <p>{t(said.id, said.count === undefined ? undefined : {count: said.count})}</p>}
    </div>
    {lost > 0 && <Alert variant="danger" title={t('files.photos.not_added', {count: lost})}>{reasons.map(reason => <p key={reason}>{t(reason)}</p>)}</Alert>}
    {refused && <Alert variant="danger" title={t(refused)} />}
    {canEdit && (offered.camera || offered.library) && <div className="file-actions" role="group" aria-label={t('files.photos.add')}>
      {offered.camera && <Button aria-disabled={adding !== null || undefined} aria-busy={adding === 'camera' || undefined} onClick={() => void add('camera')}>{t('files.photos.take')}</Button>}
      {offered.library && <Button variant="secondary" aria-disabled={adding !== null || undefined} aria-busy={adding === 'library' || undefined} onClick={() => void add('library')}>{t('files.photos.choose')}</Button>}
    </div>}
    {canEdit && <RemovedPhotos home={heading} files={files} place={place} version={record.version} onDone={async (id) => { await onChanged(); setSaid({id}); }} />}
    {open && <PhotoViewer files={files} place={place} photos={photos} start={open.photo} opener={open.opener} home={heading} label={field.label} back={object.label} canEdit={canEdit}
      onCaption={(photo, caption) => attempt(() => saveCaption(client, object.apiName, record, field.apiName, photo.id, caption), 'files.photos.caption_saved')}
      onRemove={photo => attempt(() => removePhoto(client, object.apiName, record, field.apiName, photo.id), 'files.photos.removed_one')}
      onClose={close} />}
  </section>;
}

function PhotoTile({files, place, photo, name, onOpen}: {files: FilesClient; place: FilePlace; photo: Photo; name: string; onOpen: (opener: Element) => void}) {
  const t = useT();
  const [code, setCode] = useState<string | null>(null);
  const damaged = code !== null && isDamage(code);
  return <li className={code ? 'photo-grid__wide' : undefined}>
    <button type="button" className="photo-tile" aria-haspopup="dialog" aria-label={damaged ? t.accessibleName('files.photo.damaged_name', {photo: name}) : name} onClick={event => onOpen(event.currentTarget)}>
      <FileImage files={files} address={files.address(place, photo.id, {preview: true})} alt="" onProblem={setCode}
        instead={() => <span className="file-damaged"><ImageBroken aria-hidden="true" /><span>{t(damaged ? 'files.photo.damaged' : 'files.image.failed')}{photo.caption && <><br />{quote(photo.caption)}</>}</span></span>} />
    </button>
  </li>;
}

/** The photos taken off the record, until they are erased: closed until asked for, and absent while there are none. */
function RemovedPhotos({home, files, place, version, onDone}: {home: RefObject<HTMLElement | null>; files: FilesClient; place: FilePlace; version: number; onDone: (said: MessageId) => Promise<void>}) {
  const t = useT();
  const listId = useId();
  const covered = useContext(FilesLockedContext);
  const [removed, setRemoved] = useState<RemovedFile<Photo>[]>([]);
  const [open, setOpen] = useState(false);
  const [look, setLook] = useState(0);
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  const pressed = useFocusHome(home);
  const [refused, setRefused] = useState<MessageId | null>(null);
  const [asking, setAsking] = useState<{file: string; opener: Element | null} | null>(null);
  const {object, record, field} = place;
  useEffect(() => {
    if (covered) return;
    const controller = new AbortController();
    files.removedPhotos({object, record, field}, controller.signal)
      .then(value => { if (!controller.signal.aborted) setRemoved(value); })
      .catch(() => undefined);
    return () => controller.abort();
    // The record's version changes with every photo removed or put back.
  }, [files, object, record, field, version, covered, look]);
  // One put back moves the next under the finger: that one takes a tap of its own.
  const taps = useSettled();
  const shown = removed.map(one => one.file.id).join();
  useLayoutEffect(taps.restart, [taps, shown]);
  if (removed.length === 0) return null;

  const act = async (what: () => Promise<void>, done: MessageId) => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setRefused(null);
    try {
      await what();
      await onDone(done);
    } catch (reason) {
      setRefused(refusalText(reason));
    } finally {
      setLook(value => value + 1);
      running.current = false;
      setBusy(false);
    }
  };
  return <div className="removed-photos">
    <button type="button" className="removed-photos__toggle" aria-expanded={open} aria-controls={listId} onClick={() => setOpen(value => !value)}><CaretDown aria-hidden="true" weight="bold" />{t('files.photos.removed', {count: removed.length})}</button>
    <ul id={listId} hidden={!open}>
      {open && removed.map(({file: photo, removedAt, erasedFrom}, index) => {
        const name = removedPhotoName(t, photo, index);
        const date = dayText(t, removedAt);
        return <li key={photo.id}>
          <FileImage files={files} address={files.address(place, photo.id, {preview: true, removed: true})} alt={name} instead={code => <span className="file-damaged"><ImageBroken aria-hidden="true" /><span>{t(isDamage(code) ? 'files.photo.damaged' : 'files.image.failed')}</span></span>} />
          <div>
            {photo.caption && <p className="removed-photos__caption">{quote(photo.caption)}</p>}
            {date && <p>{t('files.photos.removed_day', {date})}</p>}
            {erasedFrom && <p>{t('files.photos.erased_from', {date: dayText(t, erasedFrom)})}</p>}
          </div>
          <div className="file-actions">
            <Button variant="secondary" size="small" aria-disabled={busy || undefined} aria-label={t.accessibleName('files.photos.put_back_name', {photo: name, date})} onClick={event => { if (!taps.settled()) return; pressed.current = event.currentTarget; void act(() => files.putBack(place, photo.id), 'files.photos.put_back_done'); }}>{t('files.photos.put_back')}</Button>
            <Button variant="quiet" size="small" aria-disabled={busy || undefined} aria-haspopup="dialog" aria-label={t.accessibleName('files.photos.erase_name', {photo: name, date})} onClick={event => { if (!running.current && taps.settled()) setAsking({file: photo.id, opener: event.currentTarget}); }}>{t('files.photos.erase')}</Button>
          </div>
        </li>;
      })}
    </ul>
    {refused && <Alert variant="danger" title={t(refused)} />}
    {asking && <Question title={t('files.photos.erase_title')} confirm={t('files.photos.erase_confirm')} opener={asking.opener} onCancel={() => setAsking(null)}
      onConfirm={() => { setAsking(null); pressed.current = asking.opener; void act(() => files.erase(place, asking.file), 'files.photos.erase_done'); }}><p>{t('files.photos.erase_body')}</p></Question>}
  </div>;
}
