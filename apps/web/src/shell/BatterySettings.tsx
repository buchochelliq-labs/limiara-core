import {useEffect, useId, type RefObject} from 'react';
import {useDeviceMenu} from '../device/DeviceMenu';
import {useT} from '../i18n';

export const batterySettingsRoute = '/settings/battery';

/**
 * Settings → Battery use: the member's own battery use on this phone, from
 * the reports the device keeps, with sharing them with the workspace where
 * it is synced. Offered only in the device shell; the shared reports of
 * every device are a separate page, for those allowed to read them.
 */
export function BatterySettingsPage({onNavigate, headingRef}: {onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const titleId = useId();
  const battery = useDeviceMenu()?.battery;
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.battery.title')}); }, [t]);
  return <div className="content-canvas">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
      <h1 id={titleId} ref={headingRef} tabIndex={-1}>{t('settings.battery.title')}</h1>
      <p>{t('settings.battery.description')}</p>
    </div></header>
    {battery ? battery(titleId) : <p>{t('device.battery.summary.unavailable')}</p>}
  </div>;
}
