import React, {useCallback, useEffect, useId, useMemo, useRef, useState} from 'react';
import {ArrowDown, ArrowUp, CaretDown, CaretUp, Equals, MapPin, NavigationArrow, PushPin, SlidersHorizontal, Trash, UsersThree} from '@phosphor-icons/react';
import {Button, Select, Skeleton} from '../components/ui';
import {quote, useT} from '../i18n';
import {addressLines, mapsDirectionsUrl, mapsWebUrl, readAddress} from '../objects/address';
import type {ObjectDescription, Report} from '../objects/api';
import {formatCell} from '../objects/QueryConsole';
import {ReportChartView} from '../objects/Reports';
import {workspaceCardReport} from '../shell/data';
import type {AppCardContribution} from '../shell/types';
import {DashboardCardsError, WorkspaceCardError, type CardCompare, type DashboardCardsClient, type WorkspaceCardFailure, type WorkspaceCardsClient} from './api';
import {countTrend, prepareCard, type CardLookups, type ShownCard, type ShownRecord} from './format';
import {arrangeCards, layoutOf, moveCard, readCardLayout, setCardHidden, writeCardLayout, type ArrangedCard, type CardLayout, type CardLayoutScope} from './layout';
import {useAppearance} from '../themes/AppearanceProvider';
import {HeroOrnament} from '../themes/ornaments';
import './today.css';

type Navigate = (route: string) => void;

/** The most saved reports a workspace may add to one app (`MAX_APP_REPORT_CARDS`). */
export const MAX_WORKSPACE_CARDS = 10;

/**
 * What a member who manages reports needs to add saved reports to the app's
 * Today for the whole workspace, or take them off (ADR 0041 §5). The shell
 * offers it only on the server, to members holding `reports.manage`.
 */
export type WorkspaceCardsManagement = {
  appId: string;
  client: WorkspaceCardsClient;
  /** The saved reports the member sees. */
  reports: (signal?: AbortSignal) => Promise<Report[]>;
  /** Called after a change, so the shell reads the app's cards again. */
  onChanged: () => void;
};

export type TodayCardsProps = {
  /** The app's cards, as the host offered them, in the app's order. */
  cards: readonly AppCardContribution[];
  client: DashboardCardsClient;
  /** Reads an object's describe, for field labels and formats; failures fall back to the value's shape. */
  describe: (apiName: string, signal?: AbortSignal) => Promise<ObjectDescription>;
  /** A member's name from the users directory, when the shell can resolve it. */
  userName: (id: string) => Promise<string | undefined>;
  onNavigate: Navigate;
  /**
   * Where this device keeps the member's own order and hidden cards for
   * this app. Without it, the cards keep the app's order and cannot be
   * customised.
   */
  layoutScope?: CardLayoutScope;
  /** Adding and removing the workspace's cards, for those who may; customising needs a layout scope. */
  manage?: WorkspaceCardsManagement;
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
 * then the others in the app's order, or in the member's own order with the
 * cards they hid left out. Each loads on its own; a card the member may not
 * use, or that no longer exists, is left out.
 */
export function TodayCards({cards, client, describe, userName, onNavigate, layoutScope, manage}: TodayCardsProps) {
  const t = useT();
  const scopeKey = layoutScope ? JSON.stringify([layoutScope.workspaceId, layoutScope.memberId, layoutScope.appId]) : '';
  const [layout, setLayout] = useState<CardLayout | undefined>(() => (layoutScope ? readCardLayout(layoutScope) : undefined));
  const [customising, setCustomising] = useState(false);
  const customiseRef = useRef<HTMLButtonElement>(null);
  const panelId = useId();
  useEffect(() => {
    setLayout(layoutScope ? readCardLayout(layoutScope) : undefined);
    setCustomising(false);
    // The scope is compared by value: a new object for the same scope changes nothing.
  }, [scopeKey]);
  const arranged = useMemo(() => arrangeCards(cards, layout), [cards, layout]);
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
  if (arranged.length === 0 && !(layoutScope && manage)) return null;
  const shown = arranged.filter(item => !item.hidden);
  const finish = () => { setCustomising(false); customiseRef.current?.focus(); };
  return <>
    {layoutScope && <div className="today-toolbar">
      <Button ref={customiseRef} size="small" variant="secondary" aria-expanded={customising} aria-controls={customising ? panelId : undefined} onClick={() => (customising ? finish() : setCustomising(true))}>
        <SlidersHorizontal aria-hidden="true" />{t('today.customise.open')}
      </Button>
    </div>}
    {layoutScope && customising && <CustomisePanel id={panelId} scope={layoutScope} arranged={arranged} onLayout={setLayout} onDone={finish} manage={manage} />}
    {arranged.length === 0 ? null : shown.length === 0
      ? <p className="today-cards__all-hidden">{t('today.customise.all_hidden')}</p>
      : <div className="today-cards">
        {shown.map(({card}) => <TodayCard key={card.id} card={card} client={client} lookups={lookups} onNavigate={onNavigate} />)}
      </div>}
  </>;
}

/**
 * Customising Today: move each card up or down, show or hide it, or go back
 * to the app's order. Every change is kept on this device at once; when it
 * cannot be, it still applies until the page is left, and the member is told.
 */
function CustomisePanel({id, scope, arranged, onLayout, onDone, manage}: {id: string; scope: CardLayoutScope; arranged: ArrangedCard<AppCardContribution>[]; onLayout: (layout: CardLayout | undefined) => void; onDone: () => void; manage?: WorkspaceCardsManagement}) {
  const t = useT();
  const headingId = useId();
  const descriptionId = useId();
  const listRef = useRef<HTMLOListElement>(null);
  const [announcement, setAnnouncement] = useState('');
  const [focus, setFocus] = useState<{id: string; step: -1 | 1} | undefined>();
  useEffect(() => {
    if (!focus) return;
    // Keep focus on the moved card: on the same button, or on the other one once it reaches an end.
    const buttons = listRef.current?.querySelectorAll<HTMLButtonElement>('button[data-card]') ?? [];
    const candidates = Array.from(buttons).filter(button => button.dataset.card === focus.id && !button.disabled);
    (candidates.find(button => button.dataset.step === String(focus.step)) ?? candidates[0])?.focus();
    setFocus(undefined);
  }, [focus]);
  const keep = (next: ArrangedCard<AppCardContribution>[] | undefined, message: string) => {
    const layout = next ? layoutOf(next) : undefined;
    onLayout(layout);
    const kept = writeCardLayout(scope, layout);
    setAnnouncement(kept ? message : `${message} ${t('today.customise.not_saved')}`);
  };
  const movable = arranged.filter(item => !item.pinned);
  const [removing, setRemoving] = useState<string | undefined>();
  const [removeFailure, setRemoveFailure] = useState<{card: string; reason: WorkspaceCardFailure} | undefined>();
  const remove = (card: AppCardContribution, report: string) => {
    if (!manage || removing) return;
    setRemoving(card.id);
    setRemoveFailure(undefined);
    manage.client.remove(manage.appId, report).then(() => {
      setAnnouncement(t('today.workspace_cards.removed', {card: card.label}));
      manage.onChanged();
    }).catch(reason => {
      setRemoveFailure({card: card.label, reason: reason instanceof WorkspaceCardError ? reason.reason : 'unavailable'});
    }).finally(() => setRemoving(undefined));
  };
  return <section id={id} className="today-customise" aria-labelledby={headingId} aria-describedby={descriptionId}>
    <h2 id={headingId} className="today-customise__title">{t('today.customise.title')}</h2>
    <p id={descriptionId} className="today-customise__description">{t('today.customise.description')}</p>
    <ol ref={listRef} className="today-customise__list">
      {arranged.map(item => {
        const label = item.card.label;
        const position = movable.findIndex(candidate => candidate.card.id === item.card.id);
        return <li key={item.card.id} className={item.hidden ? 'today-customise__item today-customise__item--hidden' : 'today-customise__item'}>
          <span className="today-customise__label">
            <span className="today-customise__name">{label}</span>
            {item.pinned && <span className="today-customise__pinned"><PushPin aria-hidden="true" />{t('today.customise.pinned')}</span>}
            {item.card.workspace && <span className="today-customise__workspace"><UsersThree aria-hidden="true" />{t('today.workspace_cards.badge')}</span>}
          </span>
          <label className="today-customise__show">
            <input type="checkbox" checked={!item.hidden} aria-label={t.accessibleName('today.customise.show', {card: label})} onChange={event => {
              const hidden = !event.target.checked;
              keep(setCardHidden(arranged, item.card.id, hidden), t(hidden ? 'today.customise.hidden' : 'today.customise.shown', {card: label}));
            }} />
            <span aria-hidden="true">{t('today.customise.show_short')}</span>
          </label>
          {(() => {
            const report = manage && item.card.workspace ? workspaceCardReport(item.card.id) : undefined;
            if (item.pinned && !report) return null;
            return <span className="today-customise__moves">
              {!item.pinned && ([-1, 1] as const).map(step => <button key={step} type="button" className="ui-icon-button ui-icon-button--secondary today-customise__move" data-card={item.card.id} data-step={step}
                disabled={step === -1 ? position <= 0 : position >= movable.length - 1}
                aria-label={t.accessibleName(step === -1 ? 'today.customise.move_up' : 'today.customise.move_down', {card: label})}
                onClick={() => {
                  keep(moveCard(arranged, item.card.id, step), t(step === -1 ? 'today.customise.moved_up' : 'today.customise.moved_down', {card: label, position: position + step + 1, total: movable.length}));
                  setFocus({id: item.card.id, step});
                }}>
                {step === -1 ? <CaretUp aria-hidden="true" /> : <CaretDown aria-hidden="true" />}
              </button>)}
              {report && <button type="button" className="ui-icon-button ui-icon-button--secondary today-customise__remove" disabled={removing !== undefined}
                aria-busy={removing === item.card.id || undefined}
                aria-label={t.accessibleName('today.workspace_cards.remove', {card: label})}
                onClick={() => remove(item.card, report)}>
                <Trash aria-hidden="true" />
              </button>}
            </span>;
          })()}
        </li>;
      })}
    </ol>
    {removeFailure && <p className="today-customise__error" role="alert">{t(failureMessage(removeFailure.reason), {card: removeFailure.card})}</p>}
    {manage && <WorkspaceCardsSection manage={manage} arranged={arranged} onAdded={message => setAnnouncement(message)} />}
    <div className="today-customise__actions">
      <Button size="small" variant="secondary" onClick={() => keep(undefined, t('today.customise.reset_done'))}>{t('today.customise.reset')}</Button>
      <Button size="small" onClick={onDone}>{t('common.done')}</Button>
    </div>
    <p className="sr-only" role="status" aria-live="polite">{announcement}</p>
  </section>;
}

const failureMessages = {
  exists: 'today.workspace_cards.error.exists',
  limit: 'today.workspace_cards.error.limit',
  private: 'today.workspace_cards.error.private',
  missing: 'today.workspace_cards.error.missing',
  denied: 'today.workspace_cards.error.denied',
  unavailable: 'today.workspace_cards.error.unavailable',
} as const satisfies Record<WorkspaceCardFailure, string>;

const failureMessage = (reason: WorkspaceCardFailure) => failureMessages[reason];

type ReportsState = {status: 'loading'} | {status: 'error'} | {status: 'ready'; reports: Report[]};

/**
 * The workspace's cards for this app: a saved report shared with the
 * workspace can be added after the app's own cards, for every member who
 * can run it. Each added card is taken off from its row in the list above.
 */
function WorkspaceCardsSection({manage, arranged, onAdded}: {manage: WorkspaceCardsManagement; arranged: ArrangedCard<AppCardContribution>[]; onAdded: (message: string) => void}) {
  const t = useT();
  const headingId = useId();
  const descriptionId = useId();
  const statusId = useId();
  const [state, setState] = useState<ReportsState>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [chosen, setChosen] = useState('');
  const [adding, setAdding] = useState(false);
  const [failure, setFailure] = useState<WorkspaceCardFailure | undefined>();
  const {reports, appId, client, onChanged} = manage;
  useEffect(() => {
    const controller = new AbortController();
    setState({status: 'loading'});
    reports(controller.signal)
      .then(found => { if (!controller.signal.aborted) setState({status: 'ready', reports: found}); })
      .catch(() => { if (!controller.signal.aborted) setState({status: 'error'}); });
    return () => controller.abort();
  }, [reports, attempt]);
  const added = new Set(arranged.map(item => item.card.workspace ? workspaceCardReport(item.card.id) : undefined).filter((id): id is string => id !== undefined));
  const full = added.size >= MAX_WORKSPACE_CARDS;
  const offered = state.status === 'ready' ? state.reports.filter(report => report.visibility === 'workspace' && !added.has(report.id)) : [];
  const choice = offered.find(report => report.id === chosen) ?? offered[0];
  const add = () => {
    if (!choice || adding) return;
    setAdding(true);
    setFailure(undefined);
    client.add(appId, choice.id).then(() => {
      onAdded(t('today.workspace_cards.added', {card: choice.name}));
      setChosen('');
      onChanged();
    }).catch(reason => setFailure(reason instanceof WorkspaceCardError ? reason.reason : 'unavailable'))
      .finally(() => setAdding(false));
  };
  return <section className="today-workspace-cards" aria-labelledby={headingId} aria-describedby={descriptionId}>
    <h3 id={headingId} className="today-workspace-cards__title">{t('today.workspace_cards.title')}</h3>
    <p id={descriptionId} className="today-customise__description">{t('today.workspace_cards.description', {max: MAX_WORKSPACE_CARDS})}</p>
    {state.status === 'loading' && <Skeleton label={t.accessibleName('today.workspace_cards.loading')} lines={1} />}
    {state.status === 'error' && <div className="today-card__error">
      <p id={statusId} role="status">{t('today.workspace_cards.load_failed')}</p>
      <Button size="small" variant="secondary" aria-describedby={statusId} onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button>
    </div>}
    {state.status === 'ready' && (full
      ? <p className="today-workspace-cards__note">{t('today.workspace_cards.full', {max: MAX_WORKSPACE_CARDS})}</p>
      : offered.length === 0
        ? <p className="today-workspace-cards__note">{t(added.size > 0 ? 'today.workspace_cards.none_left' : 'today.workspace_cards.none_shared')}</p>
        : <div className="today-workspace-cards__add">
          <Select label={t('today.workspace_cards.report')} value={choice?.id ?? ''} disabled={adding} error={failure ? t(failureMessage(failure), {card: choice?.name ?? ''}) : undefined} onChange={event => { setChosen(event.target.value); setFailure(undefined); }}>
            {offered.map(report => <option key={report.id} value={report.id}>{report.name}</option>)}
          </Select>
          <Button size="small" variant="secondary" onClick={add} disabled={adding} aria-busy={adding || undefined}>{t('today.workspace_cards.add')}</Button>
        </div>)}
    {failure && <p className="sr-only" role="alert">{t(failureMessage(failure), {card: choice?.name ?? ''})}</p>}
  </section>;
}

type CardState = {status: 'loading'} | {status: 'missing'} | {status: 'error'} | {status: 'ready'; shown: ShownCard};

function TodayCard({card, client, lookups, onNavigate}: {card: AppCardContribution; client: DashboardCardsClient; lookups: CardLookups; onNavigate: Navigate}) {
  const t = useT();
  const {active} = useAppearance();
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
  // The next card is the hero: it carries the theme's ornament (ADR 0047 §4).
  const ornament = card.presentation === 'next' ? active.theme.ornament : 'none';
  return <section className={`today-card today-card--${card.presentation}${ornament === 'none' ? '' : ' today-card--ornament'}`} aria-labelledby={headingId} aria-busy={state.status === 'loading' || undefined} data-card={card.id}>
    <HeroOrnament name={ornament} />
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
      return <div className="today-count">
        <p className="today-count__value">{t.intl.formatNumber(shown.count)}</p>
        {shown.compare && <CountCompare count={shown.count} compare={shown.compare} />}
      </div>;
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

/**
 * A count's comparison period under the number: "2 yesterday", with the
 * change drawn as an arrow and a signed number, and said as a sentence, so
 * neither colour nor the arrow alone carries it.
 */
function CountCompare({count, compare}: {count: number; compare: CardCompare}) {
  const t = useT();
  const {direction, difference} = countTrend(count, compare);
  const amount = t.intl.formatNumber(compare.count);
  const change = t.intl.formatNumber(difference);
  const Icon = direction === 'up' ? ArrowUp : direction === 'down' ? ArrowDown : Equals;
  return <p className={`today-compare today-compare--${direction}`}>
    <span className="today-compare__trend" aria-hidden="true"><Icon weight="bold" />{direction === 'up' ? `+${change}` : direction === 'down' ? `\u2212${change}` : ''}</span>
    <span className="today-compare__period" aria-hidden="true">{t.rich('today.card.compare', {count: amount, label: quote(compare.label)})}</span>
    <span className="sr-only">{t.rich('today.card.compare_sentence', {direction, difference: change, count: amount, label: quote(compare.label)})}</span>
  </p>;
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
