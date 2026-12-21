import {useEffect, useId, useMemo, useState, type RefObject} from 'react';
import {Alert, Button, Skeleton} from '../components/ui';
import {useT, type MessageId} from '../i18n';
import {addressLookupProviders, offeredAddressLookupPlatforms} from './addressLookup';
import './addressLookup.css';
import {createWorkspaceSettingsClient, WorkspaceSettingsError, type AddressLookupChange, type AddressLookupPlatform, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';

export const addressLookupSettingsRoute = '/settings/address-lookup';

/** A platform's decision: undecided (`ask`), on or off. */
type Choice = 'ask' | 'on' | 'off';
const choices: readonly Choice[] = ['ask', 'on', 'off'];
const choiceOf = (decision: boolean | undefined): Choice => decision === undefined ? 'ask' : decision ? 'on' : 'off';
const decisionOf = (choice: Choice): boolean | null => choice === 'ask' ? null : choice === 'on';

const platformLabel: Record<AddressLookupPlatform, MessageId> = {
  ios: 'address_lookup.platform.ios',
  android: 'address_lookup.platform.android',
  web: 'address_lookup.platform.web',
};
const choiceLabel: Record<Choice, MessageId> = {ask: 'address_lookup.settings.ask', on: 'address_lookup.settings.on', off: 'address_lookup.settings.off'};
const stateLabel: Record<Choice, MessageId> = {ask: 'address_lookup.settings.state.ask', on: 'address_lookup.settings.state.on', off: 'address_lookup.settings.state.off'};

/**
 * Settings → Address lookup (ADR 0046 §4.3): whether the address box
 * suggests addresses from each platform's maps, decided per workspace and
 * per platform. Only the iPhone, with Apple Maps, is offered yet. Holders
 * of `maps.settings.manage` change it, and the server checks again; every
 * other member sees what was decided. Until someone decides, lookup is off
 * and the place step asks the first holder who adds an address.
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

  const legend = (platform: AddressLookupPlatform) => t('address_lookup.settings.legend', {platform: t(platformLabel[platform]), provider: addressLookupProviders[platform]?.provider ?? ''});
  const sent = (platform: AddressLookupPlatform) => t('address_lookup.settings.sent', {company: addressLookupProviders[platform]?.company ?? ''});

  if (!canManage) {
    return <div className="content-canvas">
      {header}
      <dl className="address-lookup-settings__states">
        {offeredAddressLookupPlatforms.map(platform => <div key={platform}>
          <dt>{legend(platform)}</dt>
          <dd>{t(stateLabel[choiceOf(settings.addressLookup[platform])])}</dd>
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
      const choice = chosen[platform] ?? 'ask';
      if (choice !== choiceOf(settings.addressLookup[platform])) change[platform] = decisionOf(choice);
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
          <legend>{legend(platform)}</legend>
          <p id={sentId} className="appearance__note-line">{sent(platform)}</p>
          {choices.map(choice => {
            const id = `${name}-${platform}-${choice}`;
            return <div className="appearance__option" key={choice}>
              <input type="radio" id={id} name={`${name}-${platform}`} value={choice} checked={(chosen[platform] ?? 'ask') === choice} onChange={() => { setChosen(current => ({...current, [platform]: choice})); setSaved(false); }} />
              <label htmlFor={id}>{t(choiceLabel[choice])}</label>
            </div>;
          })}
        </fieldset>;
      })}
      <p className="appearance__note-line">{t('address_lookup.settings.ask_note')}</p>
      {error && <Alert variant="danger" role="alert" title={error} />}
      <p className="appearance__saved" role="status">{saved ? t('address_lookup.settings.saved') : ''}</p>
      <div className="draft-actions"><Button type="submit" loading={saving}>{t('common.save')}</Button></div>
    </form>
  </div>;
}
