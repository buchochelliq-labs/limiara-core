import {useCallback, useEffect, useRef, useState} from 'react';
import {Alert, Button} from '../components/ui';
import {FEATURES_CHANGED_EVENT} from '../device/DeviceGate';
import {useT} from '../i18n';
import {recycleBinRoute} from './ObjectPages';
import type {RemovalClient, RemovalStatus} from './removal';

/** How often the page asks again while it is open. */
const LOOK_AGAIN_MS = 60 * 60_000;
/** How often the page looks at whether the notice is in front. */
const LOOK_MS = 500;
/** Seen on this many looks in a row, it was shown and not glimpsed. */
const LOOKS = 3;
/** Looks to let pass after a report that failed. */
const LOOKS_AFTER_FAILURE = 20;

/** Whether `element` is on the screen with nothing over it. */
function inFront(element: Element | null): boolean {
  if (!element) return false;
  const box = element.getBoundingClientRect();
  const top = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
  return top !== null && (element === top || element.contains(top));
}

/**
 * On the home of a workspace kept only on this device: says that deleted
 * records are now removed after a time, from when, and which bins hold some
 * (ADR 0055 §5). Nothing is removed before the member was told, so the page
 * reports the notice only once its text was in front of them, and with
 * empty bins only that the page was.
 */
export function RecycleBinRemovalNotice({client, onNavigate, onDismissed}: {client: RemovalClient; onNavigate: (route: string) => void; onDismissed: () => void}) {
  const t = useT();
  const [status, setStatus] = useState<RemovalStatus | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const textRef = useRef<HTMLParagraphElement>(null);
  const reporting = useRef(false);
  const refresh = useCallback(() => setAttempt(value => value + 1), []);

  useEffect(() => {
    const controller = new AbortController();
    client.status(controller.signal)
      .then(value => { if (!controller.signal.aborted) setStatus(value); })
      // Nothing is removed on the word of a page that could not ask.
      .catch(() => { if (!controller.signal.aborted) setStatus(null); });
    return () => controller.abort();
  }, [client, attempt]);
  useEffect(() => {
    const visible = () => { if (document.visibilityState === 'visible') refresh(); };
    document.addEventListener('visibilitychange', visible);
    window.addEventListener(FEATURES_CHANGED_EVENT, refresh);
    const timer = window.setInterval(visible, LOOK_AGAIN_MS);
    return () => {
      document.removeEventListener('visibilitychange', visible);
      window.removeEventListener(FEATURES_CHANGED_EVENT, refresh);
      window.clearInterval(timer);
    };
  }, [refresh]);

  // Until the date is set: watch for the notice to have been in front.
  useEffect(() => {
    if (!status || status.set) return;
    let looks = 0;
    let gone = false;
    const timer = window.setInterval(() => {
      if (reporting.current) return;
      const shown = document.visibilityState === 'visible' && (status.bins.length === 0 || inFront(textRef.current));
      looks = shown ? looks + 1 : Math.min(looks, 0);
      if (looks < LOOKS) return;
      looks = 0;
      reporting.current = true;
      client.told(status.bins.map(bin => bin.object), false)
        .then(value => { if (!gone) setStatus(value); })
        .catch(() => { looks = -LOOKS_AFTER_FAILURE; })
        .finally(() => { reporting.current = false; });
    }, LOOK_MS);
    return () => { gone = true; window.clearInterval(timer); };
  }, [client, status]);

  if (!status?.notice || status.bins.length === 0) return null;
  const dismiss = async () => {
    setBusy(true);
    setFailed(false);
    try {
      const next = await client.told(status.bins.map(bin => bin.object), true);
      setStatus(next);
      if (!next.notice) onDismissed();
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  };
  const count = status.bins.reduce((sum, bin) => sum + bin.records, 0);
  const date = t.intl.formatDate(new Date(status.removesFrom), {day: 'numeric', month: 'long'});
  return <div className="removal-notice">
    <Alert variant="warning" title={t('recycle_bin.removal.title')}>
      <p ref={textRef} data-removal-text>{t('recycle_bin.removal.body', {count, date})}</p>
      <ul className="removal-notice__bins" aria-label={t('recycle_bin.removal.bins')}>
        {status.bins.map(bin => <li key={bin.object}>
          <a href={recycleBinRoute(bin.object)} onClick={event => { event.preventDefault(); onNavigate(recycleBinRoute(bin.object)); }}>{t('recycle_bin.removal.bin', {object: bin.pluralLabel, count: bin.records})}</a>
        </li>)}
      </ul>
      {failed && <p role="alert">{t('recycle_bin.removal.dismiss_failed')}</p>}
      <Button variant="secondary" size="small" disabled={busy} aria-busy={busy || undefined} onClick={() => void dismiss()}>{t('recycle_bin.removal.dismiss')}</Button>
    </Alert>
  </div>;
}
