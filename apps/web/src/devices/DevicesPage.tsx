import React, {useEffect, useState, type RefObject} from 'react';
import {Alert, Badge, Button, EmptyState, Skeleton} from '../components/ui';
import {DevicesApiError, type DeviceRecord, type DevicesClient} from './api';
import {formatLocale, quote, useT, type MessageId} from '../i18n';
import '../objects/objects.css';
import '../device/device.css';

export const devicesRoute = '/settings/devices';

export type DevicesLoad =
  | {status: 'loading'}
  | {status: 'ready'; devices: DeviceRecord[]}
  | {status: 'denied'}
  | {status: 'unavailable'};

const platformNames: Record<string, MessageId> = {ios: 'devices.platform.ios', android: 'devices.platform.android', macos: 'devices.platform.macos', windows: 'devices.platform.windows', linux: 'devices.platform.linux'};

function platformName(platform: string, t: ReturnType<typeof useT>): string {
  const id = Object.prototype.hasOwnProperty.call(platformNames, platform) ? platformNames[platform] : undefined;
  return id ? t(id) : platform;
}

function when(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString(formatLocale(), {dateStyle: 'medium', timeStyle: 'short'});
}

function status(device: DeviceRecord): {label: MessageId; variant: 'success' | 'neutral' | 'danger'} {
  if (!device.revokedAt) return {label: 'devices.status.signed_in', variant: 'success'};
  if (device.revokedReason === 'signed_out') return {label: 'devices.status.signed_out', variant: 'neutral'};
  return {label: 'devices.status.revoked', variant: 'danger'};
}

/**
 * The devices list as markup, with every state, so tests render it
 * without a browser. Names come from the API and render as text.
 */
export function DevicesView({load, confirming, revoking, notice, address, headingRef, onNavigate, onRetry, onAsk, onCancel, onRevoke}: {
  load: DevicesLoad;
  /** The workspace address to enter in the app; none inside the app itself. */
  address?: string;
  confirming?: string;
  revoking?: string;
  notice?: string;
  headingRef?: RefObject<HTMLHeadingElement | null>;
  onNavigate: (route: string) => void;
  onRetry: () => void;
  onAsk: (device: DeviceRecord) => void;
  onCancel: () => void;
  onRevoke: (device: DeviceRecord) => void;
}) {
  const t = useT();
  return <div className="content-canvas object-page">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
      <h1 ref={headingRef} tabIndex={-1}>{t('settings.devices.title')}</h1>
      <p>{t('devices.intro')}</p>
    </div></header>
    {address && <section className="devices-address" aria-labelledby="devices-address-title">
      <h2 id="devices-address-title">{t('devices.address.title')}</h2>
      <label htmlFor="devices-address">{t('devices.address.label')}</label>
      <input id="devices-address" readOnly value={address} onFocus={event => event.currentTarget.select()} />
    </section>}
    <div className="sr-only" aria-live="polite">{notice}</div>
    {notice && <Alert variant="info" title={notice} />}
    {load.status === 'loading' && <Skeleton label={t('devices.loading')} lines={4} />}
    {load.status === 'denied' && <Alert variant="warning" title={t('devices.denied.title')}>{t('devices.denied')}</Alert>}
    {load.status === 'unavailable' && <div className="object-page__state"><Alert variant="danger" title={t('devices.unavailable.title')}>{t('common.try_again_soon')}</Alert><Button variant="secondary" onClick={onRetry}>{t('common.try_again')}</Button></div>}
    {load.status === 'ready' && load.devices.length === 0 && <EmptyState title={t('devices.empty.title')} description={t('devices.empty')} />}
    {load.status === 'ready' && load.devices.length > 0 && <div className="object-table-wrap"><table className="object-table">
      <caption className="sr-only">{t('devices.table.caption')}</caption>
      <thead><tr><th scope="col">{t('devices.table.device')}</th><th scope="col">{t('devices.table.member')}</th><th scope="col">{t('devices.table.last_seen')}</th><th scope="col">{t('devices.table.status')}</th><th scope="col"><span className="sr-only">{t('common.actions')}</span></th></tr></thead>
      <tbody>{load.devices.map(device => {
        const state = status(device);
        return <tr key={device.id}>
          <th scope="row">{device.name}<br /><small>{device.current ? t('devices.platform_current', {platform: platformName(device.platform, t)}) : platformName(device.platform, t)}</small></th>
          <td>{device.member.name ?? t('devices.former_member')}</td>
          <td>{when(device.lastSeenAt)}</td>
          <td><Badge variant={state.variant}>{t(state.label)}</Badge>{device.revokedAt && <><br /><small>{device.revokedBy?.name ? t.rich('devices.revoked_by', {when: when(device.revokedAt), name: quote(device.revokedBy.name)}) : when(device.revokedAt)}</small></>}</td>
          <td>{!device.revokedAt && (confirming === device.id
            ? <div role="group" aria-label={t.accessibleName('devices.revoke.confirm_label', {name: device.name})}>
              <Button variant="danger" size="small" loading={revoking === device.id} onClick={() => onRevoke(device)}>{t('devices.revoke.confirm')}</Button>{' '}
              <Button variant="secondary" size="small" disabled={revoking === device.id} onClick={onCancel}>{t('common.cancel')}</Button>
            </div>
            : <Button variant="secondary" size="small" aria-label={t.accessibleName('devices.revoke.named', {name: device.name})} onClick={() => onAsk(device)}>{t('devices.revoke')}</Button>)}</td>
        </tr>;
      })}</tbody>
    </table></div>}
  </div>;
}

/** Settings → Devices (ADR 0029). */
export function DevicesPage({client, address, onNavigate, headingRef}: {client: DevicesClient; address?: string; onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const [load, setLoad] = useState<DevicesLoad>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [confirming, setConfirming] = useState<string>();
  const [revoking, setRevoking] = useState<string>();
  const [notice, setNotice] = useState('');
  const t = useT();
  useEffect(() => {
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.list(controller.signal)
      .then(devices => { if (!controller.signal.aborted) setLoad({status: 'ready', devices}); })
      .catch(error => {
        if (controller.signal.aborted) return;
        setLoad({status: error instanceof DevicesApiError && error.reason === 'denied' ? 'denied' : 'unavailable'});
      });
    return () => controller.abort();
  }, [client, attempt]);
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.devices.title')}); }, [t]);

  const revoke = async (device: DeviceRecord) => {
    setRevoking(device.id);
    try {
      const revoked = await client.revoke(device.id);
      setLoad(current => current.status === 'ready' ? {status: 'ready', devices: current.devices.map(item => item.id === revoked.id ? revoked : item)} : current);
      setNotice(t('devices.revoke.done', {name: device.name}));
    } catch (error) {
      setNotice(error instanceof DevicesApiError && error.reason === 'denied'
        ? t('devices.revoke.denied', {name: device.name})
        : t('devices.revoke.failed', {name: device.name}));
    } finally {
      setRevoking(undefined);
      setConfirming(undefined);
    }
  };

  return <DevicesView load={load} confirming={confirming} revoking={revoking} notice={notice} address={address} headingRef={headingRef} onNavigate={onNavigate}
    onRetry={() => setAttempt(value => value + 1)} onAsk={device => { setNotice(''); setConfirming(device.id); }} onCancel={() => setConfirming(undefined)} onRevoke={device => void revoke(device)} />;
}
