import React, {useEffect, useState} from 'react';
import {Alert, Badge, Button, Select, Skeleton} from '../components/ui';
import {quote, useT} from '../i18n';
import {ObjectsApiError, type Member, type ObjectDescription, type ObjectRecord, type ObjectsClient, type RecordSharing, type Role} from './api';
import {fieldIssueMessage} from './issues';
import {failed, type Load} from './ObjectPages';

type Props = {
  client: ObjectsClient;
  object: ObjectDescription;
  record: ObjectRecord;
  /** Called with the record after its owner changed. */
  onTransferred: (record: ObjectRecord) => void;
};

const strong = (chunks: React.ReactNode[]) => <strong>{chunks}</strong>;

/**
 * Who owns a record and who else it is shared with (ADR 0016). Owners,
 * their managers and administrators manage shares; changing the owner needs
 * ownership, modify all or the records.transfer permission. Names come from
 * the API and are rendered as text.
 */
export function SharingPanel({client, object, record, onTransferred}: Props) {
  const t = useT();
  const rights = record.rights;
  const [sharing, setSharing] = useState<Load<RecordSharing>>({status: 'loading'});
  const [members, setMembers] = useState<Member[]>([]);
  const [roles, setRoles] = useState<Role[]>([]);
  const [attempt, setAttempt] = useState(0);
  const [notice, setNotice] = useState<React.ReactNode>(null);
  const [error, setError] = useState('');
  const [owner, setOwner] = useState('');
  const [kind, setKind] = useState<'user' | 'role'>('user');
  const [grantee, setGrantee] = useState('');
  const [access, setAccess] = useState<'read' | 'edit'>('read');
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!rights?.share && !rights?.transfer) return;
    const controller = new AbortController();
    client.members(controller.signal).then(value => { if (!controller.signal.aborted) setMembers(value.members); }).catch(() => undefined);
    client.roles(controller.signal).then(value => { if (!controller.signal.aborted) setRoles(value); }).catch(() => undefined);
    return () => controller.abort();
  }, [client, rights?.share, rights?.transfer]);

  useEffect(() => {
    if (!rights?.share) return;
    const controller = new AbortController();
    setSharing({status: 'loading'});
    client.getSharing(object.apiName, record.id, controller.signal)
      .then(value => { if (!controller.signal.aborted) setSharing({status: 'ready', value}); })
      .catch(reason => { if (!controller.signal.aborted) setSharing(failed(reason)); });
    return () => controller.abort();
  }, [client, object.apiName, record.id, record.version, rights?.share, attempt]);

  if (!rights?.share && !rights?.transfer) return null;

  const run = async (action: () => Promise<void>, done: React.ReactNode) => {
    setBusy(true);
    setError('');
    try {
      await action();
      setNotice(done);
      setAttempt(value => value + 1);
    } catch (reason) {
      setError(reason instanceof ObjectsApiError && reason.issues[0] ? fieldIssueMessage(reason.issues[0], object, t) : reason instanceof Error ? reason.message : t('objects.sharing.failed'));
    } finally {
      setBusy(false);
    }
  };

  const transfer = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!owner) return;
    const name = members.find(member => member.id === owner)?.name;
    await run(async () => {
      const moved = await client.changeOwner(object.apiName, record.id, owner, record.version);
      setOwner('');
      onTransferred(moved);
    }, name ? t.rich('objects.sharing.transferred', {record: quote(record.name), owner: quote(name)}) : t.rich('objects.sharing.transferred_unknown', {record: quote(record.name)}));
  };

  const share = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!grantee) return;
    const name = (kind === 'user' ? members : roles).find(item => item.id === grantee)?.name;
    await run(async () => {
      await client.share(object.apiName, record.id, kind, grantee, access);
      setGrantee('');
    }, name ? t.rich('objects.sharing.shared', {name: quote(name), access}) : t('objects.sharing.shared_unknown', {access}));
  };

  const ownerId = record.owner?.id;
  const candidates = kind === 'user' ? members.filter(member => member.id !== ownerId) : roles;

  return <section className="object-section" aria-labelledby="sharing-heading">
    <h2 id="sharing-heading">{t('objects.sharing.title')}</h2>
    <p>{record.owner?.name ? t.rich('objects.sharing.owned_by', {owner: quote(record.owner.name), b: strong}) : t.rich('objects.sharing.no_owner', {b: strong})} {t('objects.sharing.model', {model: object.sharingModel})}</p>
    <div className="sr-only" aria-live="polite">{notice}</div>
    {notice && <Alert variant="success" title={notice} />}
    {error && <Alert variant="danger" title={error} />}
    {rights.transfer && <form className="object-toolbar" onSubmit={event => void transfer(event)} aria-label={t('objects.sharing.transfer_ownership')}>
      <Select label={t('objects.sharing.change_owner')} value={owner} onChange={event => setOwner(event.target.value)}>
        <option value="">{t('objects.sharing.choose_member')}</option>
        {members.filter(member => member.id !== ownerId).map(member => <option key={member.id} value={member.id}>{member.name}</option>)}
      </Select>
      <Button type="submit" variant="secondary" disabled={!owner || busy}>{t('objects.sharing.transfer')}</Button>
    </form>}
    {rights.share && <>
      {sharing.status === 'loading' && <Skeleton label={t('objects.sharing.loading')} lines={2} />}
      {sharing.status !== 'loading' && sharing.status !== 'ready' && <Alert variant="danger" title={t('objects.sharing.load_failed')} />}
      {sharing.status === 'ready' && (sharing.value.shares.length === 0
        ? object.sharingModel !== 'read_write' && <p className="object-value--empty">{t('objects.sharing.empty')}</p>
        : <div className="object-table-wrap"><table className="object-table">
          <caption className="sr-only">{t('objects.sharing.shared_with')}</caption>
          <thead><tr><th scope="col">{t('objects.sharing.shared_with')}</th><th scope="col">{t('objects.sharing.access')}</th><th scope="col"><span className="sr-only">{t('common.actions')}</span></th></tr></thead>
          <tbody>{sharing.value.shares.map(item => <tr key={`${item.granteeKind}:${item.granteeId}`}>
            <th scope="row">{item.granteeName ?? t('objects.sharing.unknown')} <Badge>{t(item.granteeKind === 'role' ? 'objects.sharing.role' : 'objects.sharing.member')}</Badge></th>
            <td>{t(item.access === 'edit' ? 'objects.sharing.read_edit' : 'objects.sharing.read_only')}</td>
            <td><Button size="small" variant="quiet" disabled={busy} aria-label={item.granteeName ? t.accessibleName('objects.sharing.stop', {name: item.granteeName}) : t('objects.sharing.stop_unknown')} onClick={() => void run(() => client.unshare(object.apiName, record.id, item.granteeKind, item.granteeId), item.granteeName ? t.rich('objects.sharing.stopped', {name: quote(item.granteeName)}) : t('objects.sharing.stopped_unknown'))}>{t('objects.sharing.remove')}</Button></td>
          </tr>)}</tbody>
        </table></div>)}
      {object.sharingModel === 'read_write'
        ? <p className="object-value--empty">{t.rich('objects.sharing.open_to_all', {objects: quote(object.pluralLabel.toLowerCase())})}</p>
        : <form className="object-toolbar" onSubmit={event => void share(event)} aria-label={t('objects.sharing.form')}>
        <Select label={t('objects.sharing.share_with')} value={kind} onChange={event => { setKind(event.target.value as 'user' | 'role'); setGrantee(''); }}>
          <option value="user">{t('objects.sharing.a_member')}</option>
          <option value="role">{t('objects.sharing.everyone_in_role')}</option>
        </Select>
        <Select label={t(kind === 'user' ? 'objects.sharing.member' : 'objects.sharing.role')} value={grantee} onChange={event => setGrantee(event.target.value)}>
          <option value="">{t('objects.sharing.choose')}</option>
          {candidates.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
        </Select>
        <Select label={t('objects.sharing.access')} value={access} onChange={event => setAccess(event.target.value as 'read' | 'edit')}>
          <option value="read">{t('objects.sharing.read_only')}</option>
          <option value="edit">{t('objects.sharing.read_edit')}</option>
        </Select>
        <Button type="submit" disabled={!grantee || busy}>{t('objects.sharing.share')}</Button>
      </form>}
    </>}
  </section>;
}
