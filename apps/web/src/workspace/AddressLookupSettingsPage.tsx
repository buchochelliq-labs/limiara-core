import {useEffect, useId, useMemo, useState, type RefObject} from 'react';
import {Alert, Button, Skeleton} from '../components/ui';
import {useT, type MessageId} from '../i18n';
import {addressLookupProviders, offeredAddressLookupPlatforms} from './addressLookup';
import './addressLookup.css';
import {createWorkspaceSettingsClient, WorkspaceSettingsError, type AddressLookupChange, type AddressLookupPlatform, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';

export const addressLookupSettingsRoute = '/settings/address-lookup';

/**
 * Where a platform's suggestions come from: its own maps, which is the
 * default and how a workspace starts, or nowhere. Other providers join
 * the list as they come (ADR 0046 §4.3).
 */
type Choice = 'platform' | 'off';
const choices: readonly Choice[] = ['platform', 'off'];
/** Only turning it off is a choice that differs from the default. */
const choiceOf = (decision: boolean | undefined): Choice => decision === false ? 'off' : 'platform';

const platformLabel: Record<AddressLookupPlatform, MessageId> = {
  ios: 'address_lookup.platform.ios',
  android: 'address_lookup.platform.android',
  web: 'address_lookup.platform.web',
};

/**
 * Settings → Address lookup (ADR 0046 §4.3): where the address box's
 * suggestions come from, per workspace and per platform. It is on by
 * default, from the platform's own maps; only the iPhone, with Apple Maps,
 * is offered yet. Holders of `maps.settings.manage` change it, and the
 * server checks again; every other member sees what was chosen.
 */
export function AddressLookupSettingsPage({workspaceId, canManage, client: given, headingRef, onNavigate}: {workspaceId: string; canManage: boolean; client?: WorkspaceSettingsClient; headingRef?: RefObject<HTMLHeadingElement | null>; onNavigate?: (route: string) => void}) {
  const t = useT();
  const name = useId();
  const client = useMemo(() => given ?? createWorkspaceSettingsClient(workspaceId), [given, workspaceId]);
  const [settings, setSettings] = useState<WorkspaceSettings | null>(null);
  const [load, setLoad] = useState<'loading' | 'ready' | 'failed'>('loading');
  const [chosen, setChosen] = useState<Partial<Record<AddressLookupPlatform, Choice>>>({});
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const adopt = (value: WorkspaceSettings) => {
    setSettings(value);
    setChosen(Object.fromEntries(offeredAddressLookupPlatforms.map(platform => [platform, choiceOf(value.addressLookup[platform])])));
  };
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.address_lookup.title')}); }, [t]);
  useEffect(() => {
    const controller = new AbortController();
    setLoad('loading');
    client.get(controller.signal)
      .then(value => { if (controller.signal.aborted) return; adopt(value); setLoad('ready'); })
      .catch(() => { if (!controller.signal.aborted) setLoad('failed'); });
    return () => controller.abort();
  }, [client, attempt]);

  const breadcrumb = onNavigate
    ? <a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a>
    : t('settings.title');
  const header = <header className="page-header"><div><p className="page-header__breadcrumb">{breadcrumb}</p><h1 ref={headingRef} tabIndex={-1}>{t('settings.address_lookup.title')}</h1><p>{t('address_lookup.settings.intro')}</p></div></header>;
  if (load === 'loading') return <div className="content-canvas">{header}<Skeleton label={t('address_lookup.settings.loading')} lines={2} /></div>;
  if (load === 'failed' || !settings) return <div className="content-canvas">{header}<Alert variant="danger" title={t('address_lookup.settings.load_failed')} /><Button type="button" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>;

  const legend = (platform: AddressLookupPlatform) => t(platformLabel[platform]);
  const provider = (platform: AddressLookupPlatform) => addressLookupProviders[platform]?.provider ?? '';
  const choiceLabel = (platform: AddressLookupPlatform, choice: Choice) => choice === 'off' ? t('address_lookup.settings.off') : t('address_lookup.settings.default', {provider: provider(platform)});
  const sent = (platform: AddressLookupPlatform) => t('address_lookup.settings.sent', {company: addressLookupProviders[platform]?.company ?? ''});

  if (!canManage) {
    return <div className="content-canvas">
      {header}
      <dl className="address-lookup-settings__states">
        {offeredAddressLookupPlatforms.map(platform => <div key={platform}>
          <dt>{legend(platform)}</dt>
          <dd>{choiceOf(settings.addressLookup[platform]) === 'off' ? t('address_lookup.settings.off') : provider(platform)}</dd>
        </div>)}
      </dl>
      {offeredAddressLookupPlatforms.map(platform => <p key={platform} className="appearance__note-line">{sent(platform)}</p>)}
      <Alert variant="info" title={t('address_lookup.settings.read_only')} />
    </div>;
  }

  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaved(false);
    setError('');
    const change: AddressLookupChange = {};
    for (const platform of offeredAddressLookupPlatforms) {
      const choice = chosen[platform] ?? 'platform';
      // Back to the platform's maps is back to the default, which is on.
      if (choice !== choiceOf(settings.addressLookup[platform])) change[platform] = choice === 'off' ? false : null;
    }
    if (Object.keys(change).length === 0) { setSaved(true); return; }
    setSaving(true);
    try {
      adopt(await client.setAddressLookup(change, settings.version));
      setSaved(true);
    } catch (reason) {
      const problem = reason instanceof WorkspaceSettingsError ? reason.problem : 'unavailable';
      if (problem === 'conflict') {
        // Another setting may have changed: read them again, so a second
        // save goes against the version there now.
        setError(t('address_lookup.settings.conflict'));
        try { adopt(await client.get()); } catch { setLoad('failed'); }
      } else {
        setError(problem === 'invalid' ? t('address_lookup.settings.invalid') : problem === 'denied' ? t('address_lookup.settings.denied') : t('address_lookup.settings.save_failed'));
      }
    } finally {
      setSaving(false);
    }
  };
  return <div className="content-canvas">
    {header}
    <form className="appearance-settings" onSubmit={event => void submit(event)} noValidate aria-busy={saving || undefined}>
      {offeredAddressLookupPlatforms.map(platform => {
        const sentId = `${name}-${platform}-sent`;
        return <fieldset key={platform} aria-describedby={sentId}>
          <legend>{t('address_lookup.settings.legend', {platform: legend(platform)})}</legend>
          <p id={sentId} className="appearance__note-line">{sent(platform)}</p>
          {choices.map(choice => {
            const id = `${name}-${platform}-${choice}`;
            return <div className="appearance__option" key={choice}>
              <input type="radio" id={id} name={`${name}-${platform}`} value={choice} checked={(chosen[platform] ?? 'platform') === choice} onChange={() => { setChosen(current => ({...current, [platform]: choice})); setSaved(false); }} />
              <label htmlFor={id}>{choiceLabel(platform, choice)}</label>
            </div>;
          })}
        </fieldset>;
      })}
      {error && <Alert variant="danger" role="alert" title={error} />}
      <p className="appearance__saved" role="status">{saved ? t('address_lookup.settings.saved') : ''}</p>
      <div className="draft-actions"><Button type="submit" loading={saving}>{t('common.save')}</Button></div>
    </form>
  </div>;
}
