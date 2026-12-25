import {useCallback, useEffect, useRef, useState} from 'react';
import {Alert, Button} from '../components/ui';
import {FEATURES_CHANGED_EVENT} from '../device/DeviceGate';
import {quote, useT} from '../i18n';
import {recycleBinRoute} from './binRoute';
import type {RemovalClient, RemovalStatus} from './removal';

/** How often the page asks again while it is open. */
const LOOK_AGAIN_MS = 60 * 60_000;
/** How often the page looks at whether the notice is in front. */
const LOOK_MS = 500;
/** Seen on this many looks in a row, it was shown and not glimpsed. */
const LOOKS = 3;
/** Looks to let pass after a report that failed. */
const LOOKS_AFTER_FAILURE = 20;

/** The heights at which a part of the notice is looked at: near its top, in the middle and near its bottom. */
const HEIGHTS = [0.1, 0.5, 0.9];

/** Whether `element` is on the screen at `height` of its own, with nothing over it. */
function inFront(element: Element, height: number): boolean {
  const box = element.getBoundingClientRect();
  const top = document.elementFromPoint(box.left + box.width / 2, box.top + box.height * height);
  return top !== null && (element === top || element.contains(top));
}

/** What a report names: every object whose bin or files the notice shows. */
const named = (status: RemovalStatus) => [status.bins.map(bin => bin.object), status.files.map(kept => kept.object)] as const;
/** The parts the notice has: a sentence for each list, and the list's items. */
const partCount = ({bins, files}: RemovalStatus) => [bins, files].reduce((sum, list) => sum + (list.length > 0 ? list.length + 1 : 0), 0);

/**
 * On the home of a workspace kept only on this device: says that deleted
 * records are now removed after a time, from when, and which bins hold some,
 * and the same of files that no record holds any more (ADR 0055 §5). Nothing
 * is removed before the member was told, so the page reports the notice only
 * once its text and all it names were in front of them, together or scrolled to in turn, and with empty bins only that
 * the page was.
 */
export function RecycleBinRemovalNotice({client, onNavigate, onDismissed}: {client: RemovalClient; onNavigate: (route: string) => void; onDismissed: () => void}) {
  const t = useT();
  const [status, setStatus] = useState<RemovalStatus | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const noticeRef = useRef<HTMLDivElement>(null);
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
    // Looks in a row at each height of each part; at LOOKS it was shown.
    let looks = new Map<string, number>();
    let wait = 0;
    let gone = false;
    const timer = window.setInterval(() => {
      if (reporting.current) return;
      if (wait > 0) { wait -= 1; return; }
      const visible = document.visibilityState === 'visible';
      const look = (key: string, shown: boolean) => {
        const before = looks.get(key) ?? 0;
        if (before < LOOKS) looks.set(key, visible && shown ? before + 1 : 0);
      };
      if (partCount(status) === 0) look('page', true);
      else {
        const parts = [...noticeRef.current?.querySelectorAll('[data-removal-part]') ?? []];
        if (parts.length !== partCount(status)) return;
        parts.forEach((part, index) => HEIGHTS.forEach(height => look(`${index}:${height}`, inFront(part, height))));
      }
      if (!visible || [...looks.values()].some(count => count < LOOKS)) return;
      looks = new Map();
      reporting.current = true;
      client.told(...named(status), false)
        .then(value => { if (!gone) setStatus(value); })
        .catch(() => { wait = LOOKS_AFTER_FAILURE; })
        .finally(() => { reporting.current = false; });
    }, LOOK_MS);
    return () => { gone = true; window.clearInterval(timer); };
  }, [client, status]);

  if (!status?.notice || partCount(status) === 0) return null;
  const dismiss = async () => {
    setBusy(true);
    setFailed(false);
    try {
      const next = await client.told(...named(status), true);
      setStatus(next);
      if (!next.notice) onDismissed();
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  };
  const count = status.bins.reduce((sum, bin) => sum + bin.records, 0);
  const fileCount = status.files.reduce((sum, kept) => sum + kept.files, 0);
  const date = t.intl.formatDate(new Date(status.removesFrom), {day: 'numeric', month: 'long'});
  return <div className="removal-notice" ref={noticeRef}>
    <Alert variant="warning" title={t(status.bins.length > 0 ? 'recycle_bin.removal.title' : 'recycle_bin.removal.title_files')}>
      {status.bins.length > 0 && <><p data-removal-part>{t('recycle_bin.removal.body', {count, date})}{status.bins.some(bin => bin.restorable) && ` ${t('recycle_bin.removal.restore')}`}</p>
      {/* The parts are flex boxes: the inner span keeps the space between a bin's name and its count. */}
      <ul className="removal-notice__bins" aria-label={t('recycle_bin.removal.bins')}>
        {status.bins.map(bin => <li key={bin.object}>
          <span data-removal-part><span>{t.rich(bin.restorable ? 'recycle_bin.removal.bin' : 'recycle_bin.removal.bin_gone', {object: quote(bin.pluralLabel), count: bin.records})}</span></span>
        </li>)}
      </ul></>}
      {/* The workspace's one recycle bin (ADR 0056); a deleted object's records are not in it. */}
      {status.bins.some(bin => bin.restorable) && <a className="removal-notice__open" href={recycleBinRoute()} onClick={event => { event.preventDefault(); onNavigate(recycleBinRoute()); }}>{t('recycle_bin.removal.open')}</a>}
      {status.files.length > 0 && <><p data-removal-part>{t('recycle_bin.removal.body_files', {count: fileCount, date})}</p>
      <ul className="removal-notice__bins" aria-label={t('recycle_bin.removal.files')}>
        {status.files.map(kept => <li key={kept.object}>
          <span data-removal-part><span>{t.rich('recycle_bin.removal.bin_files', {object: quote(kept.pluralLabel), count: kept.files})}</span></span>
        </li>)}
      </ul></>}
      {failed && <p role="alert">{t('recycle_bin.removal.dismiss_failed')}</p>}
      <Button variant="secondary" size="small" disabled={busy} aria-busy={busy || undefined} onClick={() => void dismiss()}>{t('recycle_bin.removal.dismiss')}</Button>
    </Alert>
  </div>;
}
