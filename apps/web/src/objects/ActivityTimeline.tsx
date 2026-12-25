import React, {useEffect, useRef, useState} from 'react';
import {Alert, Badge, Button, Skeleton} from '../components/ui';
import {activeText, quote, useT} from '../i18n';
import {formatRecordTimestamp} from '../plugin-ui/standard-fields/model';
import {formatValue, type ObjectsClient, type QuickAction, type Timeline, type TimelineItem} from './api';
import {failed, recordRoute, type Load} from './ObjectPages';

type Navigate = (route: string) => void;

const today = () => {
  const now = new Date();
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
};

/** Whether an open item's date has passed: a date before today, or a date-time before now. */
export function isOverdue(item: TimelineItem, now: Date = new Date()): boolean {
  if (!item.open || !item.date) return false;
  if (item.dateType === 'date') return item.date < today();
  const at = Date.parse(item.date);
  return !Number.isNaN(at) && at < now.getTime();
}

/** The date an item shows, as text: its own date, or when it was logged. */
export function itemDate(item: TimelineItem): string {
  if (item.date) return formatValue({apiName: item.dateField, label: '', description: null, type: item.dateType, origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1}, item.date);
  if (!item.open && item.createdAt) return activeText('objects.activity.logged', {time: formatRecordTimestamp(item.createdAt)});
  return activeText('objects.activity.no_date');
}

type ViewProps = {
  timeline: Timeline;
  past: TimelineItem[];
  nextCursor: string | null;
  more: 'idle' | 'loading' | 'error';
  actions: QuickAction[];
  recordName: string;
  onMore: () => void;
  onRun: (action: QuickAction) => void;
  onNavigate: Navigate;
};

function Item({item, onNavigate}: {item: TimelineItem; onNavigate: Navigate}) {
  const t = useT();
  const route = recordRoute(item.object, item.id);
  return <li className="object-timeline__item">
    <Badge>{item.objectLabel}</Badge>
    <a href={route} onClick={event => { event.preventDefault(); onNavigate(route); }}>{item.name}</a>
    <span className="object-form__meta">{itemDate(item)}</span>
    {isOverdue(item) && <Badge variant="warning">{t('objects.activity.overdue')}</Badge>}
    {item.details.length > 0 && <span className="object-form__meta">{item.details.map((detail, index) => <React.Fragment key={index}>{index > 0 && ' · '}{t.rich('common.label_value', {label: quote(detail.label), value: quote(detail.value)})}</React.Fragment>)}</span>}
  </li>;
}

/** The loaded timeline: its actions, the open group, then the past group with Show more. */
export function TimelineView({timeline, past, nextCursor, more, actions, recordName, onMore, onRun, onNavigate}: ViewProps) {
  const t = useT();
  const empty = timeline.open.length === 0 && past.length === 0;
  return <>
    {actions.length > 0 && <div className="object-page__actions" role="group" aria-label={t.accessibleName('objects.activity.add_to', {record: recordName})}>
      {actions.map(action => <Button key={action.name} size="small" variant="secondary" aria-haspopup="dialog" onClick={() => onRun(action)}>{action.label}</Button>)}
    </div>}
    {empty && <p className="object-value--empty">{t('objects.activity.empty')}</p>}
    {timeline.open.length > 0 && <section className="object-related" aria-labelledby="activity-open-heading">
      <h3 id="activity-open-heading">{t('objects.activity.open')}</h3>
      <ul className="object-related__list">{timeline.open.map(item => <Item key={`${item.object}/${item.id}`} item={item} onNavigate={onNavigate} />)}</ul>
      {timeline.openMore && <p className="object-form__meta">{t('objects.activity.open_more', {count: timeline.open.length})}</p>}
    </section>}
    {past.length > 0 && <section className="object-related" aria-labelledby="activity-past-heading">
      <h3 id="activity-past-heading">{t('objects.activity.past')}</h3>
      <ul className="object-related__list">{past.map(item => <Item key={`${item.object}/${item.id}`} item={item} onNavigate={onNavigate} />)}</ul>
      {nextCursor && <Button variant="secondary" loading={more === 'loading'} onClick={onMore}>{t('common.show_more')}</Button>}
      {more === 'error' && <Alert variant="danger" title={t('objects.activity.more_failed')} />}
    </section>}
  </>;
}

/**
 * The record's Activity timeline (ADR 0033 §4): what plugin objects that
 * declare a timeline record about this record, read as the member. It
 * offers the record's quick actions that create timeline records, and
 * renders nothing when no timeline source can point at the record.
 */
export function ActivityTimeline({client, apiName, recordId, recordName, actions, refresh = 0, onRun, onNavigate}: {client: Pick<ObjectsClient, 'timeline'>; apiName: string; recordId: string; recordName: string; actions: QuickAction[]; refresh?: number; onRun: (action: QuickAction) => void; onNavigate: Navigate}) {
  const [load, setLoad] = useState<Load<Timeline>>({status: 'loading'});
  const [past, setPast] = useState<TimelineItem[]>([]);
  const [cursor, setCursor] = useState<string | null>(null);
  const [more, setMore] = useState<'idle' | 'loading' | 'error'>('idle');
  const [attempt, setAttempt] = useState(0);
  // Each first-page load starts a new generation; a Show more page from an
  // earlier one is dropped, so it never lands on top of a refreshed list.
  const generation = useRef(0);
  const paging = useRef<AbortController | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    generation.current += 1;
    paging.current?.abort();
    paging.current = null;
    // A refresh after a save keeps what is shown until the new timeline arrives.
    if (refresh === 0) setLoad({status: 'loading'});
    client.timeline(apiName, recordId, undefined, controller.signal)
      .then(value => {
        if (controller.signal.aborted) return;
        setLoad({status: 'ready', value});
        setPast(value.past);
        setCursor(value.nextCursor);
        setMore('idle');
      })
      .catch(reason => { if (!controller.signal.aborted) setLoad(failed(reason)); });
    return () => controller.abort();
  }, [client, apiName, recordId, refresh, attempt]);

  const showMore = async () => {
    if (!cursor) return;
    const mine = generation.current;
    const controller = new AbortController();
    paging.current?.abort();
    paging.current = controller;
    setMore('loading');
    try {
      const page = await client.timeline(apiName, recordId, cursor, controller.signal);
      if (controller.signal.aborted || mine !== generation.current) return;
      setPast(current => [...current, ...page.past]);
      setCursor(page.nextCursor);
      setMore('idle');
    } catch {
      if (controller.signal.aborted || mine !== generation.current) return;
      setMore('error');
    }
  };
  return <TimelineSection load={load} past={past} nextCursor={cursor} more={more} actions={actions} recordName={recordName} onRetry={() => setAttempt(value => value + 1)} onMore={() => void showMore()} onRun={onRun} onNavigate={onNavigate} />;
}

/** The section in each state; nothing at all once the timeline turns out to have no sources. */
export function TimelineSection({load, past, nextCursor, more, actions, recordName, onRetry, onMore, onRun, onNavigate}: Omit<ViewProps, 'timeline' | 'actions'> & {load: Load<Timeline>; actions: QuickAction[]; onRetry: () => void}) {
  const t = useT();
  if (load.status === 'ready' && load.value.sources === 0) return null;
  // Offered only when the timeline names them; the page already left out those the member may not run.
  const offered = load.status === 'ready' ? actions.filter(action => load.value.actions.includes(action.name)) : [];
  return <section className="object-section" aria-labelledby="activity-heading">
    <h2 id="activity-heading">{t('objects.activity.title')}</h2>
    {load.status === 'loading' && <Skeleton label={t('objects.activity.loading')} lines={3} />}
    {(load.status === 'unavailable' || load.status === 'denied' || load.status === 'missing') && <div className="object-page__state">
      <Alert variant="danger" title={t('objects.activity.load_failed')}>{t('common.try_again_soon')}</Alert>
      <Button variant="secondary" onClick={onRetry}>{t('common.try_again')}</Button>
    </div>}
    {load.status === 'ready' && <TimelineView timeline={load.value} past={past} nextCursor={nextCursor} more={more} actions={offered} recordName={recordName} onMore={onMore} onRun={onRun} onNavigate={onNavigate} />}
  </section>;
}
