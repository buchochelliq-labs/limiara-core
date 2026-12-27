import {useContext, useEffect, useLayoutEffect, useRef, useState} from 'react';
import {Alert, Button} from '../../components/ui';
import {quote, useT} from '../../i18n';
import type {FilesOnTheirWay} from './client';
import {FilesContext} from './context';
import {momentText} from './names';
import {problemText} from './problems';
import {useFocusHome, useSettled} from './taps';
import {filesChanged, isToldHere, useOnTheirWay} from './useOnTheirWay';
import './files.css';

type Places = {
  routeOf: (object: string, record: string) => string;
  /** What the record is called, or null when it cannot be read now. */
  nameOf: (object: string, record: string) => Promise<string | null>;
  onNavigate: (route: string) => void;
};

/**
 * On every page: an image that was lost while nobody was there to hear it, as
 * one the app held until the phone was unlocked, or a photo whose page had
 * gone. It stays until the member hides it.
 */
export default function RefusedImages(places: Places) {
  const t = useT();
  const files = useContext(FilesContext);
  const refused = useOnTheirWay(files).refused.filter(one => !isToldHere(one));
  const [busy, setBusy] = useState(false);
  const hiding = useRef(false);
  // Hiding one moves the next under the finger: that one takes a press of its own.
  const taps = useSettled();
  const shown = refused.map(one => one.file).join();
  useLayoutEffect(taps.restart, [taps, shown]);
  // The button that hid a notice goes with it: on to the other notices, or to the page after the last.
  const notices = useRef<HTMLDivElement>(null);
  const [home] = useState(() => ({get current() { return notices.current ?? document.querySelector<HTMLElement>('#main-content h1'); }}));
  const pressed = useFocusHome(home);
  if (!files || refused.length === 0) return null;
  const hide = async (file: string, button: Element): Promise<boolean> => {
    if (hiding.current || !taps.settled()) return true;
    hiding.current = true;
    pressed.current = button;
    setBusy(true);
    let heard = true;
    try { await files.seen(file); } catch { heard = false; } finally { hiding.current = false; setBusy(false); }
    filesChanged();
    return heard;
  };
  return <div ref={notices} className="refused-images" role="region" aria-label={t('files.refused.list')} tabIndex={-1}>
    {refused.map(one => <Notice key={one.file} one={one} busy={busy} onHide={button => hide(one.file, button)} {...places} />)}
  </div>;
}

function Notice({one: {object, record, kind, at, code}, busy, onHide, routeOf, nameOf, onNavigate}: Places & {
  one: FilesOnTheirWay['refused'][number];
  busy: boolean;
  /** Answers whether the app heard it. */
  onHide: (button: Element) => Promise<boolean>;
}) {
  const t = useT();
  const [failed, setFailed] = useState(false);
  const [name, setName] = useState<string | null>(null);
  const ask = useRef(nameOf);
  useEffect(() => { ask.current = nameOf; });
  useEffect(() => {
    let here = true;
    // In the recycle bin it has no page and no name to read: the notice does without.
    ask.current(object, record).then(value => { if (here) setName(value); }).catch(() => undefined);
    return () => { here = false; };
  }, [object, record]);
  const date = momentText(t, at);
  const route = routeOf(object, record);
  const hide = async (button: Element) => {
    setFailed(false);
    if (!await onHide(button)) setFailed(true);
  };
  return <Alert variant="danger" title={t(kind === 'signature' ? 'files.refused.title_signature' : 'files.refused.title_photo')}>
    {name && <p>{quote(name)}</p>}
    <p>{t(problemText(code))} {date ? t('files.refused.body', {date}) : t('files.refused.body_undated')}</p>
    {failed && <p>{t('files.refused.dismiss_failed')}</p>}
    <div className="file-actions">
      <a className="ui-button ui-button--secondary ui-button--small" href={route} aria-label={name ? t.accessibleName('files.refused.open_name', {record: name}) : undefined} onClick={event => { event.preventDefault(); onNavigate(route); }}><span>{t('files.refused.open')}</span></a>
      <Button variant="secondary" size="small" aria-disabled={busy || undefined} aria-label={name ? t.accessibleName('files.refused.dismiss_name', {record: name}) : undefined} onClick={event => void hide(event.currentTarget)}>{t('files.refused.dismiss')}</Button>
    </div>
  </Alert>;
}
