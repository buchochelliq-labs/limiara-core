import {useId, useMemo, useState} from 'react';
import {Alert, Button} from '../components/ui';
import {useT} from '../i18n';
import {addressLookupProviders, decideAddressLookup, type AddressLookupState} from './addressLookup';
import {createWorkspaceSettingsClient, type AddressLookupPlatform, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';
import './addressLookup.css';

/**
 * Asks, the first time, whether the workspace's address box should
 * suggest addresses from the platform's maps (ADR 0046 §4.3), for the
 * place step to show above the address. It shows only while the device
 * offers lookup and the workspace has not decided.
 *
 * - A member who can decide (`maps.settings.manage`) is asked: **Turn on**
 *   or **Not now**, saved as the workspace's setting for the platform, so
 *   no one is asked again. A version conflict reads the settings again
 *   and tries once more.
 * - Anyone else is not asked: lookup stays off, and one line says an
 *   administrator can turn it on.
 *
 * `onDecided` hands the settings as saved, so the caller can read the
 * device's state again.
 */
export function AddressLookupAsk({workspaceId, lookup, canDecide, platform = 'ios', client: given, onDecided}: {workspaceId: string; lookup: AddressLookupState; canDecide: boolean; platform?: AddressLookupPlatform; client?: WorkspaceSettingsClient; onDecided?: (settings: WorkspaceSettings) => void}) {
  const t = useT();
  const titleId = useId();
  const client = useMemo(() => given ?? createWorkspaceSettingsClient(workspaceId), [given, workspaceId]);
  const [saving, setSaving] = useState<'on' | 'off' | null>(null);
  const [answered, setAnswered] = useState<boolean | null>(null);
  const [failed, setFailed] = useState(false);
  const provider = lookup.provider ?? addressLookupProviders[platform]?.provider ?? '';
  const company = addressLookupProviders[platform]?.company ?? provider;

  if (answered !== null) {
    return <p className="address-lookup-ask__done" role="status">{answered ? t('address_lookup.ask.turned_on', {provider}) : t('address_lookup.ask.turned_off')}</p>;
  }
  if (!lookup.available || lookup.decided) return null;
  if (!canDecide) return <p className="address-lookup-ask__hint">{t('address_lookup.ask.hint')}</p>;

  const decide = async (on: boolean) => {
    setFailed(false);
    setSaving(on ? 'on' : 'off');
    try {
      const settings = await decideAddressLookup(client, platform, on);
      setAnswered(settings.addressLookup[platform] ?? on);
      onDecided?.(settings);
    } catch {
      setFailed(true);
    } finally {
      setSaving(null);
    }
  };
  return <section className="address-lookup-ask" aria-labelledby={titleId} aria-busy={saving !== null || undefined}>
    <h3 id={titleId}>{t('address_lookup.ask.title', {provider})}</h3>
    <p>{t('address_lookup.ask.body', {company})}</p>
    {failed && <Alert variant="danger" title={t('address_lookup.ask.failed')} />}
    <div className="draft-actions">
      <Button type="button" size="small" loading={saving === 'on'} disabled={saving !== null} onClick={() => void decide(true)}>{t('address_lookup.ask.turn_on')}</Button>
      <Button type="button" size="small" variant="secondary" loading={saving === 'off'} disabled={saving !== null} onClick={() => void decide(false)}>{t('address_lookup.ask.not_now')}</Button>
    </div>
  </section>;
}
