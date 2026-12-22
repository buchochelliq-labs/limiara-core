import {useEffect, useId, useMemo, useState, type RefObject} from 'react';
import {Alert, Button, Skeleton} from '../components/ui';
import {useT} from '../i18n';
import './addToContacts.css';
import {createWorkspaceSettingsClient, WorkspaceSettingsError, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';

export const addToContactsSettingsRoute = '/settings/add-to-contacts';

/**
 * Settings → Add to Contacts (ADR 0052 §2): whether members may save a
 * record's person to their iPhone's own Contacts. It is off by default: a
 * saved contact leaves the workspace and cannot be removed from the phone.
 * Holders of `contacts.export.manage` turn it on or off with one switch,
 * which saves at once, and the server checks again; every other member
 * sees whether it is on.
 */
export function AddToContactsSettingsPage({workspaceId, canManage, client: given, headingRef, onNavigate}: {workspaceId: string; canManage: boolean; client?: WorkspaceSettingsClient; headingRef?: RefObject<HTMLHeadingElement | null>; onNavigate?: (route: string) => void}) {
  const t = useT();
  const id = useId();
  const client = useMemo(() => given ?? createWorkspaceSettingsClient(workspaceId), [given, workspaceId]);
  const [settings, setSettings] = useState<WorkspaceSettings | null>(null);
  const [load, setLoad] = useState<'loading' | 'ready' | 'failed'>('loading');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.add_to_contacts.title')}); }, [t]);
  useEffect(() => {
    const controller = new AbortController();
    setLoad('loading');
    client.get(controller.signal)
      .then(value => { if (controller.signal.aborted) return; setSettings(value); setLoad('ready'); })
      .catch(() => { if (!controller.signal.aborted) setLoad('failed'); });
    return () => controller.abort();
  }, [client, attempt]);

  const breadcrumb = onNavigate
    ? <a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a>
    : t('settings.title');
  const header = <header className="page-header"><div><p className="page-header__breadcrumb">{breadcrumb}</p><h1 ref={headingRef} tabIndex={-1}>{t('settings.add_to_contacts.title')}</h1><p>{t('add_to_contacts.settings.intro')}</p></div></header>;
  if (load === 'loading') return <div className="content-canvas">{header}<Skeleton label={t('add_to_contacts.settings.loading')} lines={2} /></div>;
  if (load === 'failed' || !settings) return <div className="content-canvas">{header}<Alert variant="danger" title={t('add_to_contacts.settings.load_failed')} /><Button type="button" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>;

  const state = settings.contactsExportIos ? t('add_to_contacts.settings.on') : t('add_to_contacts.settings.off');
  if (!canManage) {
    return <div className="content-canvas">
      {header}
      <dl className="add-to-contacts-settings__state">
        <div><dt>{t('add_to_contacts.settings.label')}</dt><dd>{state}</dd></div>
      </dl>
      <p className="appearance__note-line">{t('add_to_contacts.settings.help')}</p>
      <Alert variant="info" title={t('add_to_contacts.settings.read_only')} />
    </div>;
  }

  const change = async (on: boolean) => {
    setSaved(false);
    setError('');
    setSaving(true);
    try {
      setSettings(await client.setContactsExportIos(on, settings.version));
      setSaved(true);
    } catch (reason) {
      const problem = reason instanceof WorkspaceSettingsError ? reason.problem : 'unavailable';
      if (problem === 'conflict') {
        // Another setting may have changed: read them again, so the switch
        // shows what is there and a second change goes against it.
        setError(t('add_to_contacts.settings.conflict'));
        try { setSettings(await client.get()); } catch { setLoad('failed'); }
      } else {
        setError(problem === 'invalid' ? t('add_to_contacts.settings.invalid') : problem === 'denied' ? t('add_to_contacts.settings.denied') : t('add_to_contacts.settings.save_failed'));
      }
    } finally {
      setSaving(false);
    }
  };
  return <div className="content-canvas">
    {header}
    <div className="add-to-contacts-settings" aria-busy={saving || undefined}>
      <label className="add-to-contacts-settings__switch" htmlFor={`${id}-switch`}>
        <input id={`${id}-switch`} type="checkbox" role="switch" checked={settings.contactsExportIos} disabled={saving} aria-describedby={`${id}-help`}
          onChange={event => void change(event.target.checked)} />
        <span>{t('add_to_contacts.settings.label')}</span>
      </label>
      <p id={`${id}-help`} className="add-to-contacts-settings__help">{t('add_to_contacts.settings.help')}</p>
      {error && <Alert variant="danger" role="alert" title={error} />}
      <p className="appearance__saved" role="status">{saving ? t('add_to_contacts.settings.saving') : saved ? (settings.contactsExportIos ? t('add_to_contacts.settings.saved_on') : t('add_to_contacts.settings.saved_off')) : ''}</p>
    </div>
  </div>;
}
