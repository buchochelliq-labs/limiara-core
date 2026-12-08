import {useEffect, useMemo, useState, type RefObject} from 'react';
import {Alert, Button, Skeleton, TextField} from '../components/ui';
import {createDraftSettingsClient, DraftSettingsError, type DraftSettings, type DraftSettingsClient} from './settings';
import {useT} from '../i18n';
import './drafts.css';

export const draftSettingsRoute = '/settings/record-drafts';

/**
 * Settings → Record drafts (ADR 0036 §9): how long drafts are kept after
 * their last change, 1 to 90 days, 7 by default. Shown to holders of
 * `objects.manage`; the server checks again.
 */
export function DraftSettingsPage({workspaceId, canManage, client: given, headingRef}: {workspaceId: string; canManage: boolean; client?: DraftSettingsClient; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const client = useMemo(() => given ?? createDraftSettingsClient(workspaceId), [given, workspaceId]);
  const [settings, setSettings] = useState<DraftSettings | null>(null);
  const [load, setLoad] = useState<'loading' | 'ready' | 'failed'>('loading');
  const [days, setDays] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState('');
  const [attempt, setAttempt] = useState(0);
  const t = useT();
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.record_drafts.title')}); }, [t]);
  useEffect(() => {
    if (!canManage) return;
    const controller = new AbortController();
    setLoad('loading');
    client.get(controller.signal)
      .then(value => { if (controller.signal.aborted) return; setSettings(value); setDays(String(value.expiryDays)); setLoad('ready'); })
      .catch(() => { if (!controller.signal.aborted) setLoad('failed'); });
    return () => controller.abort();
  }, [client, canManage, attempt]);

  const header = <header className="page-header"><div><p className="page-header__breadcrumb">{t('settings.title')}</p><h1 ref={headingRef} tabIndex={-1}>{t('settings.record_drafts.title')}</h1><p>{t('drafts.settings.intro')}</p></div></header>;
  if (!canManage) return <div className="content-canvas">{header}<Alert variant="warning" title={t('drafts.settings.permission.title')}>{t('drafts.settings.permission')}</Alert></div>;
  if (load === 'loading') return <div className="content-canvas">{header}<Skeleton label={t('drafts.settings.loading')} lines={2} /></div>;
  if (load === 'failed' || !settings) return <div className="content-canvas">{header}<Alert variant="danger" title={t('drafts.settings.load_failed')} /><Button type="button" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>;

  const value = Number(days);
  const valid = Number.isInteger(value) && value >= settings.minExpiryDays && value <= settings.maxExpiryDays;
  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaved('');
    const range = {min: settings.minExpiryDays, max: settings.maxExpiryDays};
    if (!valid) { setError(t('drafts.settings.invalid', range)); return; }
    setSaving(true);
    setError('');
    try {
      const next = await client.update(value, settings.version);
      setSettings(next);
      setDays(String(next.expiryDays));
      setSaved(t('drafts.settings.saved', {days: next.expiryDays}));
    } catch (reason) {
      const problem = reason instanceof DraftSettingsError ? reason.problem : 'unavailable';
      setError(problem === 'conflict' ? t('drafts.settings.conflict') : problem === 'invalid' ? t('drafts.settings.invalid', range) : problem === 'denied' ? t('drafts.settings.denied') : t('drafts.settings.save_failed'));
    } finally {
      setSaving(false);
    }
  };
  return <div className="content-canvas">
    {header}
    <form className="drafts-settings" onSubmit={event => void submit(event)} noValidate aria-busy={saving || undefined}>
      {saved && <Alert variant="success" title={saved} />}
      <TextField label={t('drafts.settings.days')} type="number" inputMode="numeric" min={settings.minExpiryDays} max={settings.maxExpiryDays} step={1} required value={days} error={error || undefined} description={t('drafts.settings.days_hint', {min: settings.minExpiryDays, max: settings.maxExpiryDays, default: settings.defaultExpiryDays})} onChange={event => setDays(event.target.value)} />
      <div className="draft-actions"><Button type="submit" loading={saving}>{t('common.save')}</Button></div>
    </form>
  </div>;
}
