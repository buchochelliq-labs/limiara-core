/** What the recycle bin asks before something goes for good, and says after (ADR 0056 §5). */
import {Fragment, type ReactNode} from 'react';
import {quote, useT, type MessageId} from '../i18n';
import {ObjectsApiError} from './api';
import type {BinRow} from './bin';
import type {BinToEmpty, EmptyingResult, Kept, Removal, RemovalEnd} from './binRemoval';
import {Question} from './Question';
import type {Deleted, DeleteReport} from './stay';

type Translate = ReturnType<typeof useT>;

/** Records a question names at most. */
const NAMED = 5;

const notThere = new Set(['resource.unavailable', 'recycle_bin.restored']);
const FEATURE_OFF = 'recycle_bin.feature_off';

type Answers = {again: boolean; opener: Element | null; onConfirm: () => void; onCancel: () => void};

export function RemovalQuestion({asked, again, ...answers}: Answers & {asked: Removal}) {
  const t = useT();
  const {going, kept, linked, atMost} = asked;
  const total = going.length + linked;
  const named = going.slice(0, NAMED);
  // A record tied to two of them, or chosen itself, is in more than one row's number.
  const adds = going.reduce((sum, item) => sum + item.linked, 0) === linked;
  const gone = kept.filter(({code}) => notThere.has(code)).length;
  const off = kept.filter(({code}) => code === FEATURE_OFF).length;
  const others = kept.length - gone - off;
  return <Question title={t(atMost ? 'recycle_bin.remove_ask_most' : 'recycle_bin.remove_ask', {count: total})} confirm={t(atMost ? 'recycle_bin.remove_count_most' : 'recycle_bin.remove_count', {count: total})} {...answers}>
    {again && <p>{t('recycle_bin.remove_again')}</p>}
    <ul>
      {named.map(({row, linked: own}) => <li key={row.id}>{adds && own > 0 ? t.rich('recycle_bin.remove_linked', {name: quote(row.name), count: own}) : quote(row.name)}</li>)}
      {going.length > NAMED && <li>{t('recycle_bin.remove_more', {count: going.length - NAMED})}</li>}
    </ul>
    {linked > 0 && (!adds || going.length > NAMED) && <p>{t(atMost ? 'recycle_bin.remove_linked_most' : 'recycle_bin.remove_linked_all', {count: linked})}</p>}
    {off > 0 && <p>{t('recycle_bin.staying', {count: off})}</p>}
    {others > 0 && <p>{t('recycle_bin.remove_stay', {count: others})}</p>}
    {gone > 0 && <p>{t('recycle_bin.removed_gone', {count: gone})}</p>}
    <p>{t('recycle_bin.remove_undo', {count: total})} {t('recycle_bin.remove_backup', {count: total})}</p>
  </Question>;
}

/** The whole bin goes, whatever the page shows of it: the question says so first. */
export function EmptyQuestion({asked, again, ...answers}: Answers & {asked: BinToEmpty}) {
  const t = useT();
  const {count, linked, unrestorable, staying} = asked;
  return <Question title={t('recycle_bin.empty_ask')} confirm={t('recycle_bin.remove_count', {count})} {...answers}>
    {again && <p>{t('recycle_bin.empty_again')}</p>}
    <ul>
      <li>{t('recycle_bin.empty_all', {count})}</li>
      {linked > 0 && <li>{t('recycle_bin.empty_linked', {count: linked})}</li>}
      {unrestorable > 0 && <li>{t('recycle_bin.empty_unrestorable', {count: unrestorable})}</li>}
      {staying > 0 && <li>{t('recycle_bin.staying', {count: staying})}</li>}
      <li>{t('recycle_bin.empty_since')}</li>
    </ul>
    <p>{t('recycle_bin.remove_undo', {count})} {t('recycle_bin.remove_backup', {count})}</p>
  </Question>;
}

/** Why nothing could be asked. */
export function askFailure(t: Translate, reason: unknown): string {
  if (reason instanceof ObjectsApiError) {
    if (reason.code === 'auth.unauthenticated') return t('recycle_bin.remove_ask_signed_out');
    if (reason.reason === 'denied') return t('recycle_bin.remove_ask_denied');
  }
  return t('recycle_bin.remove_ask_failed');
}

/** Why one record stays, and what the member can do. */
export function keptProblem(t: Translate, row: BinRow, code: Kept['code']): ReactNode {
  const id: MessageId = code === 'recycle_bin.restored' ? 'recycle_bin.remove_was_restored'
    : code === 'records.version_conflict' ? 'recycle_bin.remove_changed'
      : code === 'recycle_bin.linked_changed' ? 'recycle_bin.remove_linked_changed'
        : code === FEATURE_OFF ? 'recycle_bin.remove_feature_off' : 'recycle_bin.remove_failed';
  return t.rich(id, {name: quote(row.name)});
}

const ends = {
  signed_out: 'recycle_bin.remove_signed_out',
  another: 'recycle_bin.remove_another',
  unchecked: 'recycle_bin.remove_unchecked',
  stopped: 'recycle_bin.remove_stopped',
  locked: 'recycle_bin.remove_locked',
  denied: 'recycle_bin.remove_denied',
  unanswered: 'recycle_bin.remove_stopped',
  unavailable: 'recycle_bin.remove_unavailable',
  refused: 'recycle_bin.remove_unavailable',
} as const satisfies Record<RemovalEnd, MessageId>;

const sentences = (parts: ReactNode[]): ReactNode => <>{parts.filter(Boolean).map((part, index) => <Fragment key={index}>{index > 0 && ' '}{part}</Fragment>)}</>;

export function deletionOutcome(t: Translate, {result}: DeleteReport, {kept, gone, perhaps, there, unknown}: Deleted): ReactNode {
  const {deleted, left, ended, mayFinish} = result;
  const [only] = result.gone;
  // The server's own answer about these was that it could not: nothing is on its way.
  const failed = mayFinish ? 0 : there;
  return sentences([
    deleted === 1 && only ? t.rich('recycle_bin.removed', {name: quote(only.name)}) : deleted > 0 ? t('recycle_bin.removed_many', {count: deleted}) : perhaps + unknown === 0 && ended !== 'locked' && t('recycle_bin.removed_none'),
    perhaps > 0 && t('recycle_bin.removed_perhaps', {count: perhaps}),
    gone > 0 && t('recycle_bin.removed_gone', {count: gone}),
    kept.length > 0 && t('recycle_bin.remove_refused', {count: kept.length}),
    there - failed > 0 && t('recycle_bin.remove_pending', {count: there}),
    unknown > 0 && t('recycle_bin.remove_unknown', {count: unknown}),
    ended && left.length + failed > 0 && t(failed > 0 ? 'recycle_bin.remove_unavailable' : ends[ended], {count: left.length + failed}),
  ]);
}

/** `now` is what the bin holds after it; null when nobody said. `listed`: the list still has records, which a clock set back keeps from being counted. */
export function emptyingOutcome(t: Translate, {deleted, featureOff, remaining, ended, mayFinish}: EmptyingResult, now: BinToEmpty | null, listed: boolean): ReactNode {
  const left = now?.count ?? remaining;
  const staying = now?.staying ?? featureOff;
  const holds = now && left > 0 && t('recycle_bin.empty_holds', {count: left});
  const rest = (): ReactNode[] => {
    // The batch may have gone all the same, so what is left is told only when it was counted.
    if (ended === 'locked') return [t(ends.locked), holds];
    if (ended === 'unanswered') return !mayFinish && holds ? [t('recycle_bin.remove_unavailable', {count: left})] : [t(deleted > 0 ? 'recycle_bin.empty_unanswered' : 'recycle_bin.empty_no_answer'), holds];
    if (left > 0) return [t(ended === null ? 'recycle_bin.empty_later' : ended === 'changed' ? 'recycle_bin.empty_changed' : ends[ended], {count: left})];
    return [(staying > 0 ? ended === 'changed' : !listed && (ended === 'changed' || deleted === 0)) && t('recycle_bin.empty_already')];
  };
  return sentences([
    deleted > 0 ? t('recycle_bin.removed_many', {count: deleted}) : ended !== 'unanswered' && ended !== 'locked' && t('recycle_bin.removed_none'),
    ...rest(),
    staying > 0 && t('recycle_bin.staying', {count: staying}),
  ]);
}
