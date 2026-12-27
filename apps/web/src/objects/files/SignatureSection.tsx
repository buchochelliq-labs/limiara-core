import {CaretDown, ImageBroken} from '@phosphor-icons/react';
import {useContext, useEffect, useId, useRef, useState} from 'react';
import {Alert, Button} from '../../components/ui';
import {quote, useT} from '../../i18n';
import type {MessageId} from '../../i18n/messages';
import {FilesLockedContext} from '../../shell/FilesLocked';
import {Question} from '../Question';
import {FileProblem, signatureOf, type FilePlace, type FilesClient, type RemovedFile, type Signature, type SignedChanges} from './client';
import {FileImage} from './FileImage';
import {momentText} from './names';
import type {FileSectionProps} from './PhotosSection';
import {isDamage, refusalText} from './problems';
import {removeSignature} from './save';
import {SignScreen} from './SignScreen';
import {useFocusHome} from './taps';
import {filesChanged, useOnTheirWay} from './useOnTheirWay';

/** The signature a record's field holds: who signed and when, what changed since, and getting one (ADR 0055 §8). */
export function SignatureSection({files, client, object, record, field, canEdit, onSaved, onChanged, date, fieldLabel}: FileSectionProps & {
  /** The record's date, for the person who signs. */
  date?: string;
  /** What a field of the object is called. */
  fieldLabel: (apiName: string) => string;
}) {
  const t = useT();
  const headingId = useId();
  const heading = useRef<HTMLHeadingElement>(null);
  const pressed = useFocusHome(heading);
  const covered = useContext(FilesLockedContext);
  const place: FilePlace = {object: object.apiName, record: record.id, field: field.apiName};
  const signature = signatureOf(record.values[field.apiName]);
  /** The record as it was on the screen when the space to sign was opened, and the signature it then had. */
  const [signing, setSigning] = useState<{version: number; replaces: string | null; title: string; date?: string; opener: Element | null} | null>(null);
  /** Another signature came meanwhile: whether to replace that one, while the save waits for the answer. */
  const [meanwhile, setMeanwhile] = useState<{signature: Signature; opener: Element | null; answer: (yes: boolean) => void} | null>(null);
  const [asking, setAsking] = useState<{act: 'replace' | 'remove'; signature: Signature; opener: Element | null} | null>(null);
  const [said, setSaid] = useState<MessageId | null>(null);
  const [refused, setRefused] = useState<MessageId | null>(null);
  const waiting = useOnTheirWay(files).waiting.some(file => file.object === place.object && file.record === place.record && file.field === place.field);
  const before = useRef(false);
  const changed = useRef(onChanged);
  useEffect(() => { changed.current = onChanged; });
  useEffect(() => {
    if (before.current && !waiting) void changed.current();
    before.current = waiting;
  }, [waiting]);

  const sign = (replaces: string | null, opener: Element | null) => { pressed.current = opener; setSaid(null); setRefused(null); setSigning({version: record.version, replaces, title: record.name, date, opener}); };
  /**
   * Saves over the signature the member knows of. One that came meanwhile is
   * replaced only if they say so, each by its own question, and the person
   * who signed need not sign again. Answers why nothing was saved, or null.
   */
  const signOver = async (image: string, signer: string, from: NonNullable<typeof signing>, opener: Element | null): Promise<MessageId | null> => {
    let replaces = from.replaces;
    for (;;) {
      try {
        await files.sign(place, {image, signer, replaces, shownVersion: from.version});
        return null;
      } catch (reason) {
        if (!(reason instanceof FileProblem) || reason.kept || reason.code !== 'records.signature_changed') throw reason;
      }
      const now = await onChanged();
      if (!now) return 'files.problem.signature_again';
      const there = signatureOf(now.values[field.apiName]);
      if (!there) { setSigning({...from, replaces: null}); return 'files.problem.signature_gone'; }
      if (there.id === replaces) return 'files.problem.signature_again';
      const yes = await new Promise<boolean>(answer => setMeanwhile({signature: there, opener, answer}));
      setMeanwhile(null);
      if (!yes) return 'files.problem.signature_kept';
      replaces = there.id;
      setSigning({...from, replaces});
    }
  };
  const save = async (image: string, signer: string): Promise<MessageId | null> => {
    if (!signing) return null;
    const opener = document.activeElement;
    try {
      const stopped = await signOver(image, signer, signing, opener);
      if (stopped) return stopped;
      setSigning(null);
      await onChanged();
      setSaid('files.signature.saved');
      return null;
    } catch (reason) {
      // The app has it, and saves it itself: the person need not sign again.
      if (reason instanceof FileProblem && reason.kept) { setSigning(null); filesChanged(); return null; }
      // What the page shows is not what the app holds: read again, so that the next try can be taken.
      if (reason instanceof FileProblem && reason.code === 'records.shown_version_invalid') await onChanged();
      return refusalText(reason);
    }
  };
  const remove = async (id: string) => {
    setSaid(null);
    setRefused(null);
    try {
      onSaved(await removeSignature(client, object.apiName, record, field.apiName, id));
      setSaid('files.signature.removed_one');
    } catch (reason) {
      setRefused(refusalText(reason));
      await onChanged();
    }
  };
  const signer = signature?.signer ?? '';

  return <section className="object-section file-section" aria-labelledby={headingId}>
    <h2 ref={heading} id={headingId} tabIndex={-1}>{field.label}</h2>
    {signature
      ? <SignatureCard files={files} signature={signature} address={files.address(place, signature.id)} />
      : <p className="object-value--empty"><span aria-hidden="true">{t('files.signature.empty')}</span><span className="sr-only">{t.accessibleName('files.signature.empty_name', {field: field.label})}</span></p>}
    {signature && !covered && <ChangedAfterSigning files={files} place={place} signature={signature.id} version={record.version} fieldLabel={fieldLabel} />}
    <div className="file-section__said" role="status">
      {waiting && <p>{t('files.signature.waiting')}</p>}
      {said && <p>{t(said)}</p>}
    </div>
    {refused && <Alert variant="danger" title={t(refused)} />}
    {canEdit && !waiting && <div className="file-actions">
      {signature
        ? <>
          <Button variant="secondary" size="small" aria-haspopup="dialog" aria-label={t.accessibleName('files.signature.replace_name', {signer})} onClick={event => setAsking({act: 'replace', signature, opener: event.currentTarget})}>{t('files.signature.replace')}</Button>
          <Button variant="quiet" size="small" aria-haspopup="dialog" aria-label={t.accessibleName('files.signature.remove_name', {signer})} onClick={event => setAsking({act: 'remove', signature, opener: event.currentTarget})}>{t('files.signature.remove')}</Button>
        </>
        : <Button key="get" variant="secondary" aria-haspopup="dialog" onClick={event => sign(null, event.currentTarget)}>{t('files.signature.get')}</Button>}
    </div>}
    {canEdit && <EarlierSignatures files={files} place={place} version={record.version} />}
    {asking && <Question title={t(asking.act === 'replace' ? 'files.signature.replace_title' : 'files.signature.remove_title')} confirm={t(asking.act === 'replace' ? 'files.signature.replace_confirm' : 'files.signature.remove_confirm')} opener={asking.opener} onCancel={() => setAsking(null)}
      onConfirm={() => { setAsking(null); if (asking.act === 'replace') sign(asking.signature.id, asking.opener); else { pressed.current = asking.opener; void remove(asking.signature.id); } }}>
      <p>{t.rich(asking.act === 'replace' ? 'files.signature.replace_body' : 'files.signature.remove_body', {signer: quote(asking.signature.signer)})}</p>
    </Question>}
    {meanwhile && <Question key={meanwhile.signature.id} title={t('files.signature.replace_title')} confirm={t('files.signature.replace_meanwhile')} opener={meanwhile.opener} onCancel={() => meanwhile.answer(false)} onConfirm={() => meanwhile.answer(true)}>
      <p>{t.rich('files.signature.replace_body', {signer: quote(meanwhile.signature.signer)})}</p>
    </Question>}
    {signing && <SignScreen opener={signing.opener} home={heading} label={field.label} back={object.label} title={signing.title} date={signing.date} onSave={save} onClose={() => setSigning(null)} />}
  </section>;
}

function SignatureCard({files, signature, address}: {files: FilesClient; signature: Signature; address: string}) {
  const t = useT();
  const when = momentText(t, signature.signedAt);
  return <div className="signature-card">
    <div className="signature-card__paper">
      <FileImage files={files} address={address} alt={t.accessibleName('files.signature.of', {signer: signature.signer, date: when})}
        instead={code => <p className="file-damaged"><ImageBroken aria-hidden="true" /><span>{t(isDamage(code) ? 'files.signature.damaged' : 'files.image.failed')}</span></p>} />
    </div>
    <p><strong>{quote(signature.signer)}</strong></p>
    {when && <p className="signature-card__when">{t('files.signature.signed', {date: when})}</p>}
  </div>;
}

/** What the record's history says changed since it was signed; silence is only for "nothing". */
function ChangedAfterSigning({files, place, signature, version, fieldLabel}: {files: FilesClient; place: FilePlace; signature: string; version: number; fieldLabel: (apiName: string) => string}) {
  const t = useT();
  const [found, setFound] = useState<SignedChanges | 'unknown' | null>(null);
  const {object, record, field} = place;
  useEffect(() => {
    const controller = new AbortController();
    files.changes({object, record, field}, controller.signal)
      .then(value => { if (!controller.signal.aborted) setFound(value); })
      .catch(() => { if (!controller.signal.aborted) setFound('unknown'); });
    return () => controller.abort();
  }, [files, object, record, field, signature, version]);
  if (found === 'unknown') return <p className="signature-changes">{t('files.signature.changes_failed')}</p>;
  // The answer is about another signature: the record is about to be read again.
  if (!found || found.signature !== signature) return null;
  return <>
    {found.fields.length > 0 && <p className="signature-changes">{t.rich('files.signature.changed', {fields: quote(t.intl.formatList(found.fields.map(fieldLabel), {type: 'conjunction'}))})}</p>}
    {found.unrecorded && <p className="signature-changes">{t('files.signature.unrecorded')}</p>}
  </>;
}

/** Signatures that were replaced or removed, until they are erased: to be seen, and nothing else. */
function EarlierSignatures({files, place, version}: {files: FilesClient; place: FilePlace; version: number}) {
  const t = useT();
  const listId = useId();
  const covered = useContext(FilesLockedContext);
  const [earlier, setEarlier] = useState<RemovedFile<Signature>[]>([]);
  const [open, setOpen] = useState(false);
  const {object, record, field} = place;
  useEffect(() => {
    if (covered) return;
    const controller = new AbortController();
    files.removedSignatures({object, record, field}, controller.signal)
      .then(value => { if (!controller.signal.aborted) setEarlier(value); })
      .catch(() => undefined);
    return () => controller.abort();
  }, [files, object, record, field, version, covered]);
  if (earlier.length === 0) return null;
  return <div className="removed-photos">
    <button type="button" className="removed-photos__toggle" aria-expanded={open} aria-controls={listId} onClick={() => setOpen(value => !value)}><CaretDown aria-hidden="true" weight="bold" />{t('files.signature.earlier', {count: earlier.length})}</button>
    <ul id={listId} className="removed-photos__signatures" hidden={!open}>
      {open && earlier.map(({file}) => <li key={file.id}><SignatureCard files={files} signature={file} address={files.address(place, file.id, {removed: true})} /></li>)}
    </ul>
  </div>;
}
