import {useEffect, useMemo, useState, type RefObject} from 'react';
import {Alert, Button, Select, Skeleton} from '../components/ui';
import {createWorkspaceSettingsClient, timeZoneNames, WorkspaceSettingsError, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';
import {useT} from '../i18n';

export const timeZoneSettingsRoute = '/settings/time-zone';

/**
 * Settings → Time zone (ADR 0045 E2): the time zone "today" is read in.
 * Without a choice the system's is used. Shown to holders of
 * `objects.manage`; the server checks again.
 */
export function TimeZoneSettingsPage({workspaceId, canManage, client: given, headingRef}: {workspaceId: string; canManage: boolean; client?: WorkspaceSettingsClient; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const client = useMemo(() => given ?? createWorkspaceSettingsClient(workspaceId), [given, workspaceId]);
  const [settings, setSettings] = useState<WorkspaceSettings | null>(null);
  const [load, setLoad] = useState<'loading' | 'ready' | 'failed'>('loading');
  const [zone, setZone] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState('');
  const [attempt, setAttempt] = useState(0);
  const t = useT();
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.time_zone.title')}); }, [t]);
  useEffect(() => {
    if (!canManage) return;
    const controller = new AbortController();
    setLoad('loading');
    client.get(controller.signal)
      .then(value => { if (controller.signal.aborted) return; setSettings(value); setZone(value.timeZone ?? ''); setLoad('ready'); })
      .catch(() => { if (!controller.signal.aborted) setLoad('failed'); });
    return () => controller.abort();
  }, [client, canManage, attempt]);
  const names = useMemo(() => timeZoneNames(settings?.timeZone ?? null), [settings]);

  const header = <header className="page-header"><div><p className="page-header__breadcrumb">{t('settings.title')}</p><h1 ref={headingRef} tabIndex={-1}>{t('settings.time_zone.title')}</h1><p>{t('time_zone.settings.intro')}</p></div></header>;
  if (!canManage) return <div className="content-canvas">{header}<Alert variant="warning" title={t('time_zone.settings.permission.title')}>{t('time_zone.settings.permission')}</Alert></div>;
  if (load === 'loading') return <div className="content-canvas">{header}<Skeleton label={t('time_zone.settings.loading')} lines={2} /></div>;
  if (load === 'failed' || !settings) return <div className="content-canvas">{header}<Alert variant="danger" title={t('time_zone.settings.load_failed')} /><Button type="button" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>;

  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaved('');
    setSaving(true);
    setError('');
    try {
      const next = await client.update(zone === '' ? null : zone, settings.version);
      setSettings(next);
      setZone(next.timeZone ?? '');
      setSaved(next.timeZone ? t('time_zone.settings.saved', {zone: next.effectiveTimeZone}) : t('time_zone.settings.saved_system', {zone: next.effectiveTimeZone}));
    } catch (reason) {
      const problem = reason instanceof WorkspaceSettingsError ? reason.problem : 'unavailable';
      setError(problem === 'conflict' ? t('time_zone.settings.conflict') : problem === 'invalid' ? t('time_zone.settings.invalid') : problem === 'denied' ? t('time_zone.settings.denied') : t('time_zone.settings.save_failed'));
    } finally {
      setSaving(false);
    }
  };
  return <div className="content-canvas">
    {header}
    <form className="drafts-settings" onSubmit={event => void submit(event)} noValidate aria-busy={saving || undefined}>
      {saved && <Alert variant="success" title={saved} />}
      <Select label={t('time_zone.settings.zone')} value={zone} error={error || undefined} description={t('time_zone.settings.zone_hint', {zone: settings.effectiveTimeZone})} onChange={event => setZone(event.target.value)}>
        <option value="">{t('time_zone.settings.system')}</option>
        {names.map(name => <option key={name} value={name}>{name.replaceAll('_', ' ')}</option>)}
      </Select>
      <div className="draft-actions"><Button type="submit" loading={saving}>{t('common.save')}</Button></div>
    </form>
  </div>;
}
