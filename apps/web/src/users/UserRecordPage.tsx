import {useEffect, useState, type RefObject} from 'react';
import {Alert, Button, Skeleton} from '../components/ui';
import {useT} from '../i18n';
import {formatRecordTimestamp} from '../plugin-ui/standard-fields/model';
import {UsersApiError, type UserRecord, type UsersClient} from './api';

export type UserLoad = {status: 'loading'} | {status: 'ready'; user: UserRecord} | {status: 'missing'} | {status: 'unavailable'};

type Props = {
  userId: string;
  onNavigate?: (route: string) => void;
  client: UsersClient;
  headingRef?: RefObject<HTMLHeadingElement | null>;
  onTitle?: (title: string) => void;
};

/** A workspace member's user record, linked from Created by and Last modified by. */
export function UserRecordPage({userId, client, headingRef, onTitle, onNavigate}: Props) {
  const t = useT();
  const [load, setLoad] = useState<UserLoad>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.getUser(userId, controller.signal)
      .then(user => setLoad({status: 'ready', user}))
      .catch(error => {
        if (controller.signal.aborted) return;
        setLoad({status: error instanceof UsersApiError && error.reason === 'missing' ? 'missing' : 'unavailable'});
      });
    return () => controller.abort();
  }, [client, userId, attempt]);

  const title = load.status === 'ready' ? load.user.name : t('shell.title.user');
  useEffect(() => onTitle?.(title), [onTitle, title]);

  return <UserRecordView load={load} title={title} headingRef={headingRef} onNavigate={onNavigate} onRetry={() => setAttempt(value => value + 1)} />;
}

/** The user record in each load state; rendered by `UserRecordPage`. */
export function UserRecordView({load, title, headingRef, onRetry, onNavigate}: {load: UserLoad; title: string; headingRef?: RefObject<HTMLHeadingElement | null>; onRetry: () => void; onNavigate?: (route: string) => void}) {
  const t = useT();
  // A field a device's local workspace does not hold (see `UserRecord`).
  const unknown = t('user_record.unknown');
  return <div className="content-canvas user-record">
    <header className="page-header">
      <div><p className="page-header__breadcrumb">{t('user_record.breadcrumb')}</p><h1 ref={headingRef} tabIndex={-1}>{title}</h1></div>
    </header>
    {load.status === 'loading' && <Skeleton label={t('user_record.loading')} lines={4} />}
    {load.status === 'missing' && <Alert variant="warning" title={t('user_record.missing_title')}>{t('user_record.missing')}</Alert>}
    {load.status === 'unavailable' && <div className="user-record__state"><Alert variant="danger" title={t('user_record.unavailable_title')}>{t('user_record.unavailable')}</Alert><Button variant="secondary" onClick={() => onRetry()}>{t('common.try_again')}</Button></div>}
    {load.status === 'ready' && <section aria-label={t('user_record.details')} className="meta-record-summary">
      <dl className="meta-display-fields">
        <div><dt>{t('drafts.kept.name')}</dt><dd>{load.user.name}</dd></div>
        <div><dt>{t('user_record.email')}</dt><dd>{load.user.email === undefined ? unknown : load.user.email ? <a href={`mailto:${load.user.email}`}>{load.user.email}</a> : t('common.not_provided')}</dd></div>
        <div><dt>{t('user_record.roles')}</dt><dd>{load.user.roles === undefined ? unknown : load.user.roles.length ? load.user.roles.join(', ') : t('user_record.no_roles')}</dd></div>
        <div><dt>{t('user_record.reports_to')}</dt><dd>{load.user.manager === undefined ? unknown : load.user.manager ? <a href={`/users/${encodeURIComponent(load.user.manager.id)}`} onClick={event => { if (!onNavigate) return; event.preventDefault(); onNavigate(`/users/${encodeURIComponent(load.user.manager?.id ?? '')}`); }}>{load.user.manager.name ?? t('common.former_member')}</a> : t('user_record.no_one')}</dd></div>
        <div><dt>{t('user_record.since')}</dt><dd>{load.user.createdAt === undefined ? unknown : formatRecordTimestamp(load.user.createdAt) || t('common.not_recorded')}</dd></div>
      </dl>
    </section>}
  </div>;
}
