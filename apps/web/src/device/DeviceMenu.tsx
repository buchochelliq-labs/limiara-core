import {createContext, useContext, useId, type ReactNode} from 'react';
import {useT} from '../i18n';

/**
 * What the device shell puts in the app's menu while a workspace is open:
 * the open workspace's section (its name and state, what needs attention,
 * features, backups and delete, with their panels), and the
 * way out of it (close, sign out or leave the demonstration), which goes at
 * the very bottom of the menu; and the device's battery use, which
 * Settings shows. Outside the device shell nothing is
 * provided, and the shell shows nothing more.
 */
export type DeviceMenu = {
  /** The workspace section's content, under its heading. */
  section: ReactNode;
  /** Closing the workspace, or signing out of it, with its confirmation. */
  exit: ReactNode;
  /** Something about the workspace needs the member's attention. */
  attention: boolean;
  /** A recovery key is on screen: nothing may close the menu that holds it. */
  holdOpen: boolean;
  /**
   * The member's battery use on this device, for Settings: renders the
   * reports under the page's own heading (its id). Absent where the
   * device keeps no reports.
   */
  battery?: (titleId: string) => ReactNode;
};

const DeviceMenuContext = createContext<DeviceMenu | undefined>(undefined);

export const DeviceMenuProvider = DeviceMenuContext.Provider;

/** The device's menu content, or nothing outside the device shell. */
export function useDeviceMenu(): DeviceMenu | undefined {
  return useContext(DeviceMenuContext);
}

/** The open workspace's section of the menu, under a "Workspace" heading. */
export function DeviceMenuSection() {
  const t = useT();
  const id = useId();
  const menu = useDeviceMenu();
  if (!menu) return null;
  return <section className="device-menu" aria-labelledby={id}>
    <h2 id={id} className="device-menu__title">{t('shell.breadcrumb.workspace')}</h2>
    {menu.section}
  </section>;
}

/** Closing the workspace, at the very bottom of the menu. */
export function DeviceMenuExit() {
  const menu = useDeviceMenu();
  if (!menu) return null;
  return <div className="device-menu-exit">{menu.exit}</div>;
}
