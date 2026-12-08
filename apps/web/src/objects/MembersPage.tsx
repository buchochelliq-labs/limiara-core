import React, {useEffect, useState, type RefObject} from 'react';
import {Alert, Button, Select, Skeleton} from '../components/ui';
import {ObjectsApiError, type Member, type ObjectsClient} from './api';
import {failed, type Load} from './ObjectPages';
import {useT} from '../i18n';
import './objects.css';

export const membersRoute = '/settings/members';

/**
 * Settings → Members: who each member reports to (ADR 0016). Managers see
 * and edit what their reports own on objects that grant access using
 * hierarchies. Changing a line needs the Manage members permission.
 */
export function MembersPage({client, onNavigate, headingRef}: {client: Pick<ObjectsClient, 'members' | 'setManager'>; onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const [load, setLoad] = useState<Load<{members: Member[]; canManage: boolean}>>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [notice, setNotice] = useState('');
  const [saving, setSaving] = useState('');
  const t = useT();
  useEffect(() => {
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.members(controller.signal)
      .then(value => { if (!controller.signal.aborted) setLoad({status: 'ready', value}); })
      .catch(error => { if (!controller.signal.aborted) setLoad(failed(error)); });
    return () => controller.abort();
  }, [client, attempt]);
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.members.title')}); }, [t]);

  const change = async (member: Member, managerId: string) => {
    setSaving(member.id);
    try {
      await client.setManager(member.id, managerId || null);
      const manager = load.status === 'ready' ? load.value.members.find(item => item.id === managerId) : undefined;
      setNotice(manager ? t('members.notice.reports_to', {member: member.name, manager: manager.name}) : t('members.notice.reports_to_no_one', {member: member.name}));
      setAttempt(value => value + 1);
    } catch (error) {
      setNotice(error instanceof ObjectsApiError && error.code === 'members.reporting_cycle'
        ? t('members.notice.cycle', {member: member.name})
        : t('members.notice.failed', {member: member.name}));
    } finally {
      setSaving('');
    }
  };

  return <div className="content-canvas object-page">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
      <h1 ref={headingRef} tabIndex={-1}>{t('settings.members.title')}</h1>
      <p>{t('members.intro')}</p>
    </div></header>
    <div className="sr-only" aria-live="polite">{notice}</div>
    {notice && <Alert variant="info" title={notice} />}
    {load.status === 'loading' && <Skeleton label={t('members.loading')} lines={4} />}
    {load.status !== 'loading' && load.status !== 'ready' && <div className="object-page__state"><Alert variant="danger" title={t('members.load_failed')}>{t('common.try_again_soon')}</Alert><Button variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>}
    {load.status === 'ready' && !load.value.canManage && <Alert variant="info" title={t('members.read_only.title')}>{t('members.read_only')}</Alert>}
    {load.status === 'ready' && <div className="object-table-wrap"><table className="object-table">
      <caption className="sr-only">{t('members.table.caption')}</caption>
      <thead><tr><th scope="col">{t('members.table.member')}</th><th scope="col">{t('members.table.reports_to')}</th></tr></thead>
      <tbody>{load.value.members.map(member => {
        const manager = load.value.members.find(item => item.id === member.managerId);
        return <tr key={member.id}>
          <th scope="row"><a href={`/users/${encodeURIComponent(member.id)}`} onClick={event => { event.preventDefault(); onNavigate(`/users/${encodeURIComponent(member.id)}`); }}>{member.name}</a></th>
          <td>{load.value.canManage
            ? <Select label={t.accessibleName('members.reports_to_label', {member: member.name})} hideLabel value={member.managerId ?? ''} disabled={saving === member.id} onChange={event => void change(member, event.target.value)}>
              <option value="">{t('members.no_one')}</option>
              {load.value.members.filter(item => item.id !== member.id).map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
            </Select>
            : manager?.name ?? t('members.no_one')}</td>
        </tr>;
      })}</tbody>
    </table></div>}
  </div>;
}
