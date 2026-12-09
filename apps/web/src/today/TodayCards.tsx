import React, {useCallback, useEffect, useId, useMemo, useState} from 'react';
import {MapPin, NavigationArrow} from '@phosphor-icons/react';
import {Button, Skeleton} from '../components/ui';
import {useT} from '../i18n';
import {addressLines, mapsDirectionsUrl, mapsWebUrl, readAddress} from '../objects/address';
import type {ObjectDescription} from '../objects/api';
import {formatCell} from '../objects/QueryConsole';
import {ReportChartView} from '../objects/Reports';
import type {AppCardContribution} from '../shell/types';
import {DashboardCardsError, type DashboardCardsClient} from './api';
import {orderCards, prepareCard, type CardLookups, type ShownCard, type ShownRecord} from './format';
import './today.css';

type Navigate = (route: string) => void;

export type TodayCardsProps = {
  /** The app's cards, as the host offered them, in the app's order. */
  cards: readonly AppCardContribution[];
  client: DashboardCardsClient;
  /** Reads an object's describe, for field labels and formats; failures fall back to the value's shape. */
  describe: (apiName: string, signal?: AbortSignal) => Promise<ObjectDescription>;
  /** A member's name from the users directory, when the shell can resolve it. */
  userName: (id: string) => Promise<string | undefined>;
  onNavigate: Navigate;
};

/** A link inside the shell: navigates in place, with a real address for a new tab. */
function ShellLink({route, onNavigate, children, className}: {route: string; onNavigate: Navigate; children: React.ReactNode; className?: string}) {
  return <a href={route} className={className} onClick={event => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button !== 0) return;
    event.preventDefault();
    onNavigate(route);
  }}>{children}</a>;
}

/**
 * The cards of an app's Today home (ADR 0041 §5): a `next` card first,
 * then the others in the app's order. Each loads on its own; a card the
 * member may not use, or that no longer exists, is left out.
 */
export function TodayCards({cards, client, describe, userName, onNavigate}: TodayCardsProps) {
  const ordered = useMemo(() => orderCards(cards), [cards]);
  // One describe and one name lookup per object and member for the whole page.
  const lookups = useMemo<CardLookups>(() => {
    const describes = new Map<string, Promise<ObjectDescription | null>>();
    const names = new Map<string, Promise<string | undefined>>();
    return {
      describe(apiName) {
        let found = describes.get(apiName);
        if (!found) { found = describe(apiName).catch(() => null); describes.set(apiName, found); }
        return found;
      },
      userName(id) {
        let found = names.get(id);
        if (!found) { found = userName(id).catch(() => undefined); names.set(id, found); }
        return found;
      },
    };
  }, [describe, userName]);
  if (ordered.length === 0) return null;
  return <div className="today-cards">
    {ordered.map(card => <TodayCard key={card.id} card={card} client={client} lookups={lookups} onNavigate={onNavigate} />)}
  </div>;
}

type CardState = {status: 'loading'} | {status: 'missing'} | {status: 'error'} | {status: 'ready'; shown: ShownCard};

function TodayCard({card, client, lookups, onNavigate}: {card: AppCardContribution; client: DashboardCardsClient; lookups: CardLookups; onNavigate: Navigate}) {
  const t = useT();
  const headingId = useId();
  const errorId = useId();
  const [state, setState] = useState<CardState>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setState({status: 'loading'});
    client.card(card.id, card.presentation, controller.signal)
      .then(body => prepareCard(body, lookups))
      .then(shown => { if (!controller.signal.aborted) setState({status: 'ready', shown}); })
      .catch(reason => {
        if (controller.signal.aborted) return;
        setState({status: reason instanceof DashboardCardsError && reason.reason === 'missing' ? 'missing' : 'error'});
      });
    return () => controller.abort();
  }, [client, card.id, card.presentation, lookups, attempt]);
  const retry = useCallback(() => setAttempt(value => value + 1), []);
  // A card the member cannot use reads exactly like one that does not exist: neither is shown.
  if (state.status === 'missing') return null;
  return <section className={`today-card today-card--${card.presentation}`} aria-labelledby={headingId} aria-busy={state.status === 'loading' || undefined} data-card={card.id}>
    <header className="today-card__header">
      <h2 id={headingId} className="today-card__title">{card.route ? <ShellLink route={card.route} onNavigate={onNavigate}>{card.label}</ShellLink> : card.label}</h2>
      {card.description && <p className="today-card__description">{card.description}</p>}
    </header>
    {state.status === 'loading' && <Skeleton label={t.accessibleName('today.card.loading', {card: card.label})} lines={card.presentation === 'count' ? 1 : 3} />}
    {state.status === 'error' && <div className="today-card__error">
      <p id={errorId} role="status">{t('today.card.failed')}</p>
      <Button size="small" variant="secondary" aria-describedby={errorId} onClick={retry}>{t('common.try_again')}</Button>
    </div>}
    {state.status === 'ready' && <CardBodyView card={card} shown={state.shown} onNavigate={onNavigate} />}
  </section>;
}

function CardBodyView({card, shown, onNavigate}: {card: AppCardContribution; shown: ShownCard; onNavigate: Navigate}) {
  const t = useT();
  switch (shown.presentation) {
    case 'count':
      return <p className="today-count"><span className="today-count__value">{t.intl.formatNumber(shown.count)}</span></p>;
    case 'next':
      return shown.record ? <NextRecord record={shown.record} onNavigate={onNavigate} /> : <p className="today-card__empty">{t('today.card.empty_next')}</p>;
    case 'list':
      return shown.records.length === 0
        ? <p className="today-card__empty">{t('today.card.empty_list')}</p>
        : <ul className="today-list">{shown.records.map(record => <li key={record.id} className="today-list__item">
          <RecordName record={record} onNavigate={onNavigate} />
          {record.fields.length > 0 && <Fields record={record} />}
        </li>)}</ul>;
    case 'report':
      return <ReportCard card={card} shown={shown} />;
  }
}

function RecordName({record, onNavigate}: {record: ShownRecord; onNavigate: Navigate}) {
  const t = useT();
  const name = record.name || t('today.card.unnamed');
  return <span className="today-record__name">{record.route ? <ShellLink route={record.route} onNavigate={onNavigate}>{name}</ShellLink> : name}</span>;
}

function Fields({record}: {record: ShownRecord}) {
  return <dl className="today-fields">
    {record.fields.map(field => <div key={field.key} className="today-fields__item"><dt>{field.label}</dt><dd>{field.text}</dd></div>)}
  </dl>;
}

/** The `next` card's record: its name, its fields and, with an address, where it is and how to get there (ADR 0041 §3). */
function NextRecord({record, onNavigate}: {record: ShownRecord; onNavigate: Navigate}) {
  const t = useT();
  const newTabId = useId();
  const address = readAddress(record.address);
  const maps = address ? mapsWebUrl(address) : null;
  const directions = address ? mapsDirectionsUrl(address) : null;
  return <div className="today-next">
    <p className="today-next__name"><RecordName record={record} onNavigate={onNavigate} /></p>
    {record.fields.length > 0 && <Fields record={record} />}
    {address && <address className="today-next__address" aria-label={t('today.card.address')}>
      <MapPin aria-hidden="true" weight="fill" />
      <span>{addressLines(address).map((line, index) => <span key={index} className="today-next__line">{line}</span>)}</span>
    </address>}
    {(maps || directions) && <div className="today-next__actions">
      {directions && <a className="ui-button ui-button--primary ui-button--medium today-action" href={directions} target="_blank" rel="noopener noreferrer" aria-describedby={newTabId}><span><NavigationArrow aria-hidden="true" weight="fill" />{t('today.card.directions')}</span></a>}
      {maps && <a className="ui-button ui-button--secondary ui-button--medium today-action" href={maps} target="_blank" rel="noopener noreferrer" aria-describedby={newTabId}><span><MapPin aria-hidden="true" />{t('today.card.open_in_maps')}</span></a>}
      <span id={newTabId} hidden>{t('today.card.new_tab')}</span>
    </div>}
  </div>;
}

/** A column key as a heading: the field's API name without its plugin, in words. */
function columnHeading(key: string): string {
  const name = key.includes(':') ? key.slice(key.lastIndexOf(':') + 1) : key;
  const words = name.replace(/_/g, ' ').trim();
  return words ? `${words[0]?.toUpperCase() ?? ''}${words.slice(1)}` : key;
}

/** A `report` card: the report's chart when it has one, else its rows as a table. */
function ReportCard({card, shown}: {card: AppCardContribution; shown: Extract<ShownCard, {presentation: 'report'}>}) {
  const t = useT();
  if (shown.rows.length === 0) return <p className="today-card__empty">{t('today.card.empty_report')}</p>;
  const result = {object: '', columns: shown.columns, rows: shown.rows, nextCursor: null};
  const charted = shown.report.chart !== 'table' && shown.report.valueColumn !== null;
  if (charted) return <div className="today-report"><ReportChartView report={shown.report} result={result} /></div>;
  return <div className="today-report object-table-wrap"><table className="object-table today-report__table">
    <caption className="sr-only">{t('today.card.report_rows', {card: card.label})}</caption>
    <thead><tr>{shown.columns.map(column => <th key={column.key} scope="col">{columnHeading(column.key)}</th>)}</tr></thead>
    <tbody>{shown.rows.map((row, index) => <tr key={index}>{shown.columns.map(column => <td key={column.key}>{formatCell(row[column.key])}</td>)}</tr>)}</tbody>
  </table></div>;
}
