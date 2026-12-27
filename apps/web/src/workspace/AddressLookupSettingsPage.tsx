import {Fragment, useContext, useEffect, useId, useMemo, useState, type RefObject} from 'react';
import {Alert, Button, Select, Skeleton} from '../components/ui';
import {useLanguage, useT, type MessageId} from '../i18n';
import {AddressLookupContext} from './AddressFinder';
import {addressLookupCountries, addressLookupProviders, offeredAddressLookupPlatforms, type PlaceLists} from './addressLookup';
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
 * is offered yet. Whether the phone may also look up saved addresses, for
 * its map and the arrival prompt, is asked apart (§4.4). Holders of `maps.settings.manage` change it, and the
 * server checks again; every other member sees what was chosen.
 */
export function AddressLookupSettingsPage({workspaceId, canManage, client: given, headingRef, onNavigate}: {workspaceId: string; canManage: boolean; client?: WorkspaceSettingsClient; headingRef?: RefObject<HTMLHeadingElement | null>; onNavigate?: (route: string) => void}) {
  const t = useT();
  const {formatLocale} = useLanguage();
  const names = useMemo(() => new Intl.DisplayNames([formatLocale], {type: 'region'}), [formatLocale]);
  const listed = useMemo(() => new Intl.ListFormat(formatLocale, {type: 'conjunction'}), [formatLocale]);
  const name = useId();
  const client = useMemo(() => given ?? createWorkspaceSettingsClient(workspaceId), [given, workspaceId]);
  const [settings, setSettings] = useState<WorkspaceSettings | null>(null);
  const [load, setLoad] = useState<'loading' | 'ready' | 'failed'>('loading');
  const [chosen, setChosen] = useState<Partial<Record<AddressLookupPlatform, Choice>>>({});
  /** Whether the phone may look up saved addresses: only after a yes of its own. */
  const [positions, setPositions] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [saved, setSaved] = useState(false);
  const [attempt, setAttempt] = useState(0);
  /** Whether this device sends a country now; `null` while it is not known, or lookup is not on here. */
  const [here, setHere] = useState<boolean | null>(null);
  /** The places this device has in the app itself, for what their licence asks to be shown. */
  const [places, setPlaces] = useState<PlaceLists | null>(null);
  const adopt = (value: WorkspaceSettings) => {
    setSettings(value);
    setPositions(value.addressLookup.saved_ios === true);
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

  // The device's shell says whether a country is sent, never which; a browser has none to ask.
  const device = useContext(AddressLookupContext)?.client;
  useEffect(() => {
    const controller = new AbortController();
    setHere(null);
    setPlaces(null);
    if (device && settings) device.state(controller.signal).then(state => {
      if (controller.signal.aborted) return;
      if (state.available && state.on) setHere(state.countryUsed);
      setPlaces(state.lists ?? null);
    }, () => undefined);
    return () => controller.abort();
  }, [device, settings]);

  const breadcrumb = onNavigate
    ? <a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a>
    : t('settings.title');
  const header = <header className="page-header"><div><p className="page-header__breadcrumb">{breadcrumb}</p><h1 ref={headingRef} tabIndex={-1}>{t('settings.address_lookup.title')}</h1><p>{t('address_lookup.settings.intro')}</p></div></header>;
  if (load === 'loading') return <div className="content-canvas">{header}<Skeleton label={t('address_lookup.settings.loading')} lines={2} /></div>;
  if (load === 'failed' || !settings) return <div className="content-canvas">{header}<Alert variant="danger" title={t('address_lookup.settings.load_failed')} /><Button type="button" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>;

  const legend = (platform: AddressLookupPlatform) => t(platformLabel[platform]);
  const provider = (platform: AddressLookupPlatform) => addressLookupProviders[platform]?.provider ?? '';
  const choiceLabel = (platform: AddressLookupPlatform, choice: Choice) => choice === 'off' ? t('address_lookup.settings.off') : t('address_lookup.settings.default', {provider: provider(platform)});
  const sent = (platform: AddressLookupPlatform) => [
    t('address_lookup.settings.sent', {company: addressLookupProviders[platform]?.company ?? ''}),
    addressLookupCountries[platform] !== 'none' && t('address_lookup.settings.sent_country', {platform: legend(platform)}),
  ].filter(Boolean).join(' ');

  const positionsLegend = t('address_lookup.settings.positions', {platform: legend('ios')});
  const positionsSent = t('address_lookup.settings.positions_sent', {company: addressLookupProviders.ios?.company ?? ''});
  const savedOn = settings.addressLookup.saved_ios === true && settings.addressLookup.ios !== false;

  // The country that goes with what is typed (ADR 0046 §4.3): which ones can, where it comes from without a time zone, and whether this device sends one now.
  // Before it, what is not sent where the app has a list of places of its own (§4.5).
  const country = <>{offeredAddressLookupPlatforms.filter(platform => settings.addressLookup[platform] !== false).map(platform => <p key={platform} className="appearance__note-line">{t('address_lookup.settings.listed', {company: addressLookupProviders[platform]?.company ?? ''})}</p>)}
  {offeredAddressLookupPlatforms.filter(platform => settings.addressLookup[platform] !== false && addressLookupCountries[platform] !== 'none').map(platform => {
    const taken = addressLookupCountries[platform];
    const countries = typeof taken === 'object' ? taken.map(code => names.of(code) ?? code) : undefined;
    return <Fragment key={platform}>
      {countries && <p className="appearance__note-line">{t('address_lookup.settings.countries', {countries: listed.format(countries)})}</p>}
      {settings.timeZone === null && <p className="appearance__note-line">{t('address_lookup.settings.no_country', {platform: legend(platform)})}</p>}
    </Fragment>;
  })}
  {here !== null && <p className="appearance__note-line">{t(here ? 'address_lookup.settings.here_yes' : 'address_lookup.settings.here_no')}</p>}</>;

  const credits = places && <section aria-labelledby={`${name}-places`}>
    <h2 id={`${name}-places`}>{t('address_lookup.settings.places')}</h2>
    <p className="appearance__note-line">{t('address_lookup.settings.places_from', {source: places.credit, licence: places.licence})}</p>
    {places.statements.map(statement => <p key={statement} className="appearance__note-line">{statement}</p>)}
  </section>;

  if (!canManage) {
    return <div className="content-canvas">
      {header}
      <dl className="address-lookup-settings__states">
        {offeredAddressLookupPlatforms.map(platform => <div key={platform}>
          <dt>{t('address_lookup.settings.legend', {platform: legend(platform)})}</dt>
          <dd>{choiceOf(settings.addressLookup[platform]) === 'off' ? t('address_lookup.settings.off') : provider(platform)}</dd>
        </div>)}
        <div>
          <dt>{positionsLegend}</dt>
          <dd>{savedOn ? t('address_lookup.settings.positions_on') : t('address_lookup.settings.off')}</dd>
        </div>
      </dl>
      {offeredAddressLookupPlatforms.map(platform => <p key={platform} className="appearance__note-line">{sent(platform)}</p>)}
      {country}
      <p className="appearance__note-line">{positionsSent}</p>
      {credits}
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
    if (chosen.ios !== 'off' && positions !== (settings.addressLookup.saved_ios === true)) change.saved_ios = positions;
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
      {offeredAddressLookupPlatforms.map(platform => <Select key={platform} id={`${name}-${platform}`} label={t('address_lookup.settings.legend', {platform: legend(platform)})} description={sent(platform)} value={chosen[platform] ?? 'platform'} onChange={event => { const choice = event.target.value as Choice; setChosen(current => ({...current, [platform]: choice})); setSaved(false); }}>
        {choices.map(choice => <option key={choice} value={choice}>{choiceLabel(platform, choice)}</option>)}
      </Select>)}
      {country}
      <Select id={`${name}-positions`} label={positionsLegend} description={positionsSent} value={positions && chosen.ios !== 'off' ? 'on' : 'off'} disabled={chosen.ios === 'off'} onChange={event => { setPositions(event.target.value === 'on'); setSaved(false); }}>
        <option value="off">{t('address_lookup.settings.off')}</option>
        <option value="on">{t('address_lookup.settings.positions_on')}</option>
      </Select>
      {error && <Alert variant="danger" role="alert" title={error} />}
      <p className="appearance__saved" role="status">{saved ? t('address_lookup.settings.saved') : ''}</p>
      <div className="draft-actions"><Button type="submit" loading={saving}>{t('common.save')}</Button></div>
    </form>
    {credits}
  </div>;
}
