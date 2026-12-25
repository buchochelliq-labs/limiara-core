import {useContext, useLayoutEffect, useRef, useState} from 'react';
import {Alert, Button} from '../../components/ui';
import {useT} from '../../i18n';
import {FilesContext} from './context';
import {momentText} from './names';
import {problemText} from './problems';
import {useSettled} from './taps';
import {filesChanged, isToldHere, useOnTheirWay} from './useOnTheirWay';
import './files.css';

/**
 * On every page: an image that was lost while nobody was there to hear it, as
 * one the app held until the phone was unlocked, or a photo whose page had
 * gone. It stays until the member hides it.
 */
export default function RefusedImages({routeOf, onNavigate}: {routeOf: (object: string, record: string) => string; onNavigate: (route: string) => void}) {
  const t = useT();
  const files = useContext(FilesContext);
  const refused = useOnTheirWay(files).refused.filter(one => !isToldHere(one));
  const [busy, setBusy] = useState(false);
  const hiding = useRef(false);
  // Hiding one moves the next under the finger: that one takes a press of its own.
  const taps = useSettled();
  const shown = refused.map(one => one.file).join();
  useLayoutEffect(taps.restart, [taps, shown]);
  const [failed, setFailed] = useState(false);
  if (!files || refused.length === 0) return null;
  const hide = async (file: string) => {
    if (hiding.current || !taps.settled()) return;
    hiding.current = true;
    setBusy(true);
    setFailed(false);
    try { await files.seen(file); } catch { setFailed(true); } finally { hiding.current = false; setBusy(false); }
    filesChanged();
  };
  return <div className="refused-images">
    {refused.map(({file, object, record, kind, at, code}) => {
      const date = momentText(t, at);
      const route = routeOf(object, record);
      return <Alert key={file} variant="danger" title={t(kind === 'signature' ? 'files.refused.title_signature' : 'files.refused.title_photo')}>
        <p>{t(problemText(code))} {date ? t('files.refused.body', {date}) : t('files.refused.body_undated')}</p>
        {failed && <p>{t('files.refused.dismiss_failed')}</p>}
        <div className="file-actions">
          <a className="ui-button ui-button--secondary ui-button--small" href={route} onClick={event => { event.preventDefault(); onNavigate(route); }}><span>{t('files.refused.open')}</span></a>
          <Button variant="secondary" size="small" aria-disabled={busy || undefined} onClick={() => void hide(file)}>{t('files.refused.dismiss')}</Button>
        </div>
      </Alert>;
    })}
  </div>;
}
