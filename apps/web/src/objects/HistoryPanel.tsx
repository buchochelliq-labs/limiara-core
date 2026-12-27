import {useEffect, useState} from 'react';
import {Alert, Button, Skeleton} from '../components/ui';
import {activeText, useT} from '../i18n';
import {formatRecordTimestamp} from '../plugin-ui/standard-fields/model';
import {formatValue, type ChangeSource, type HistoryEntry, type ObjectDescription, type ObjectRecord, type ObjectsClient, type QuickAction, type UserReference} from './api';
import {failed, type Load} from './ObjectPages';

type Props = {
  client: ObjectsClient;
  object: ObjectDescription;
  record: ObjectRecord;
  /** The quick actions the member is offered here, for their labels. */
  actions?: readonly Pick<QuickAction, 'name' | 'label'>[];
  onNavigate: (route: string) => void;
};

const assistants: ReadonlySet<string> = new Set(['siri', 'gemini']);

/**
 * What a change came through (#233), as "via …" text, or null when it was
 * not recorded. Details are ids and API names from the server, shown only
 * where they name something a member recognises (an automation or quick
 * action); device and client ids are not shown.
 */
export function describeSource(source: ChangeSource, actions: readonly Pick<QuickAction, 'name' | 'label'>[] = []): string | null {
  if (!source) return null;
  switch (source.kind) {
    case 'automation': return source.detail ? activeText('objects.history.via_automation', {name: source.detail}) : activeText('objects.history.via', {source: 'automation'});
    // By its label, never its technical name: an action the member is not offered here is not named.
    // The history holds the name only, so if an action was deleted and another took its name, a change
    // made with the first shows the label of the second.
    case 'quick_action': {
      const label = actions.find(action => action.name === source.detail)?.label;
      return label ? activeText('objects.history.via_quick_action', {name: label}) : activeText('objects.history.via', {source: 'quick_action'});
    }
    case 'assistant': return activeText('objects.history.via', {source: source.detail && assistants.has(source.detail) ? source.detail : 'assistant'});
    case 'web': case 'api_client': case 'device': case 'import': case 'system': return activeText('objects.history.via', {source: source.kind});
    // A source this build does not know: nothing, rather than the wrong thing.
    default: return null;
  }
}

/**
 * The record's tracked changes, newest first (ADR 0017). Values are data
 * from the API and are rendered as text; lookups show names only for
 * records the viewer can see.
 */
export function HistoryPanel({client, object, record, actions, onNavigate}: Props) {
  const t = useT();
  const [entries, setEntries] = useState<HistoryEntry[]>([]);
  const [related, setRelated] = useState<Record<string, string>>({});
  const [cursor, setCursor] = useState<string | null>(null);
  const [load, setLoad] = useState<Load<true>>({status: 'loading'});
  const [more, setMore] = useState(false);

  useEffect(() => {
    if (!object.trackHistory) return;
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.history(object.apiName, record.id, undefined, controller.signal)
      .then(page => {
        if (controller.signal.aborted) return;
        setEntries(page.entries);
        setRelated(page.related);
        setCursor(page.nextCursor);
        setLoad({status: 'ready', value: true});
      })
      .catch(reason => { if (!controller.signal.aborted) setLoad(failed(reason)); });
    return () => controller.abort();
    // record.version reloads history after every save on this page.
  }, [client, object.apiName, object.trackHistory, record.id, record.version]);

  if (!object.trackHistory) return null;

  const loadMore = async () => {
    if (!cursor) return;
    setMore(true);
    try {
      const page = await client.history(object.apiName, record.id, cursor);
      setEntries(current => [...current, ...page.entries]);
      setRelated(current => ({...current, ...page.related}));
      setCursor(page.nextCursor);
    } catch {
      setLoad({status: 'unavailable'});
    } finally {
      setMore(false);
    }
  };

  const fieldLabel = (field: string) => field === 'name' ? object.nameLabel : field === 'owner' ? t('objects.history.owner') : object.fields.find(item => item.apiName === field)?.label ?? field;
  const user = (reference: UserReference) => reference
    ? <a href={`/users/${encodeURIComponent(reference.id)}`} onClick={event => { event.preventDefault(); onNavigate(`/users/${encodeURIComponent(reference.id)}`); }}>{reference.name ?? t('common.former_member')}</a>
    : <span className="object-value--empty">{t('common.not_recorded')}</span>;
  // The member who made the change, and what it came through.
  const changedBy = (entry: HistoryEntry) => {
    const via = describeSource(entry.source, actions);
    return <td>{user(entry.changedBy)}{via && <span className="object-history__source"> {via}</span>}</td>;
  };
  const value = (entry: HistoryEntry, side: 'old' | 'new') => {
    if (entry.field === 'owner') return user(side === 'old' ? entry.oldUser : entry.newUser);
    const raw = side === 'old' ? entry.oldValue : entry.newValue;
    const field = object.fields.find(item => item.apiName === entry.field);
    const text = field ? formatValue(field, raw, related) : raw === null || raw === undefined ? '' : String(raw);
    return text ? text : <span className="object-value--empty">{t('objects.history.blank')}</span>;
  };

  return <section className="object-section" aria-labelledby="history-heading">
    <h2 id="history-heading">{t('objects.history.title')}</h2>
    {load.status === 'loading' && <Skeleton label={t('objects.history.loading')} lines={3} />}
    {load.status !== 'loading' && load.status !== 'ready' && <Alert variant="danger" title={t('objects.history.load_failed')} />}
    {load.status === 'ready' && entries.length === 0 && <p className="object-value--empty">{t('objects.history.empty')}</p>}
    {load.status === 'ready' && entries.length > 0 && <div className="object-table-wrap"><table className="object-table">
      <caption className="sr-only">{t.accessibleName('objects.history.caption', {record: record.name})}</caption>
      <thead><tr><th scope="col">{t('objects.history.date')}</th><th scope="col">{t('objects.history.field')}</th><th scope="col">{t('objects.history.user')}</th><th scope="col">{t('objects.history.original')}</th><th scope="col">{t('objects.history.new')}</th></tr></thead>
      <tbody>{entries.map(entry => <tr key={entry.id}>
        <td>{formatRecordTimestamp(entry.changedAt)}</td>
        {entry.kind === 'changed'
          ? <><th scope="row">{fieldLabel(entry.field ?? '')}</th>{changedBy(entry)}<td>{value(entry, 'old')}</td><td>{value(entry, 'new')}</td></>
          : <><th scope="row">{t('objects.history.kind', {kind: entry.kind})}</th>{changedBy(entry)}<td /><td /></>}
      </tr>)}</tbody>
    </table></div>}
    {load.status === 'ready' && cursor && <div><Button variant="secondary" loading={more} onClick={() => void loadMore()}>{t('objects.history.older')}</Button></div>}
  </section>;
}
