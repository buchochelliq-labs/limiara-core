import {useEffect, useId, type RefObject} from 'react';
import {Alert, Button} from '../components/ui';
import {inDeviceShell} from '../device/session';
import {useT} from '../i18n';
import {COLOUR_MODES, type ColourMode} from '../themes/apply';
import {resolveTheme, useAppearance} from '../themes/AppearanceProvider';
import {ORIGINAL, ORIGINAL_ID} from '../themes/original';
import {parseColour, type Theme} from '../themes/validate';
import {WorkspaceDefaultTheme} from '../themes/WorkspaceDefaultTheme';
import type {WorkspaceSettingsClient} from '../workspace/settings';

export const appearanceSettingsRoute = '/settings/appearance';

const modeLabel = {system: 'settings.appearance.mode_system', light: 'settings.appearance.mode_light', dark: 'settings.appearance.mode_dark'} as const satisfies Record<ColourMode, string>;

/** A few of a theme's colours by day, drawn from parsed values only. */
function Swatches({theme}: {theme: Theme}) {
  const roles = ['canvas', 'surface', 'primary', 'hero', 'link'] as const;
  return <span className="appearance__swatches" aria-hidden="true">
    {roles.map(role => {
      const rgb = parseColour(theme.light[role]);
      return rgb ? <span key={role} className="appearance__swatch" style={{backgroundColor: `rgb(${rgb.join(' ')})`}} /> : null;
    })}
  </span>;
}

/**
 * Settings → Appearance (ADR 0047 §8): the workspace's default theme
 * first, then each other theme it offers, and light or dark. A choice
 * applies at once and is kept for this browser or device and workspace;
 * in a browser the workspace keeps a copy too, and the page says whether
 * that copy was saved. Holders of `workspace.settings.manage` also get
 * the workspace's default (`workspaceDefault`).
 * Theme names and descriptions are plugin data, shown as text.
 */
export function AppearanceSettingsPage({onNavigate, headingRef, workspaceDefault}: {onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>; workspaceDefault?: {workspaceId: string; onChanged: () => void; client?: WorkspaceSettingsClient}}) {
  const t = useT();
  const {themes, appearance, active, setAppearance, inWorkspace, saved, retrySave} = useAppearance();
  const name = useId();
  const descriptionId = `${name}-description`;
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.appearance.title')}); }, [t]);
  const fallback = resolveTheme(themes, null);
  const options: {value: string; theme: Theme; note?: string}[] = [
    {value: '', theme: fallback.theme, note: t('settings.appearance.workspace_default')},
    ...(fallback.id === ORIGINAL_ID ? [] : [{value: ORIGINAL_ID, theme: ORIGINAL}]),
    ...themes.offered.filter(theme => theme.id !== fallback.id).map(theme => ({value: theme.id, theme})),
  ];
  // A chosen theme the workspace no longer offers shows as its default.
  const selected = appearance.theme !== null && active.id === appearance.theme ? appearance.theme : '';
  return <div className="content-canvas">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
      <h1 ref={headingRef} tabIndex={-1}>{t('settings.appearance.title')}</h1>
      <p id={descriptionId}>{t('settings.appearance.intro')}</p>
    </div></header>
    <form className="appearance-settings" onSubmit={event => event.preventDefault()}>
      <fieldset aria-describedby={descriptionId}>
        <legend>{t('settings.appearance.theme_legend')}</legend>
        {options.map(option => {
          const id = `${name}-theme-${option.value || 'default'}`;
          return <div className="appearance__option" key={option.value || 'default'}>
            <input type="radio" id={id} name="theme" value={option.value} checked={selected === option.value} onChange={() => setAppearance({...appearance, theme: option.value || null})} />
            <label htmlFor={id}>
              <Swatches theme={option.theme} />
              <span className="appearance__text"><span className="appearance__name">{option.theme.label}</span> <span className="appearance__note">{option.note ?? option.theme.description ?? ''}</span></span>
            </label>
          </div>;
        })}
      </fieldset>
      <fieldset>
        <legend>{t('settings.appearance.mode_legend')}</legend>
        {COLOUR_MODES.map(mode => {
          const id = `${name}-mode-${mode}`;
          return <div className="appearance__option" key={mode}>
            <input type="radio" id={id} name="mode" value={mode} checked={appearance.mode === mode} onChange={() => setAppearance({...appearance, mode})} />
            <label htmlFor={id}>{t(modeLabel[mode])}</label>
          </div>;
        })}
      </fieldset>
      <p className="appearance__note-line">{inWorkspace ? (inDeviceShell() ? t('settings.appearance.workspace_note_device') : t('settings.appearance.workspace_note')) : inDeviceShell() ? t('settings.appearance.device_note') : t('settings.appearance.browser_note')}</p>
      <p className="appearance__saved" role="status">{saved === 'saving' ? t('settings.appearance.saving') : saved === 'saved' ? t('settings.appearance.saved') : ''}</p>
      {saved === 'failed' ? <Alert variant="warning" role="alert" title={t(inDeviceShell() ? 'settings.appearance.save_failed' : 'settings.appearance.save_failed_browser')}>
        <Button type="button" variant="secondary" onClick={retrySave}>{t('common.try_again')}</Button>
      </Alert> : null}
    </form>
    {workspaceDefault ? <WorkspaceDefaultTheme workspaceId={workspaceDefault.workspaceId} themes={themes} client={workspaceDefault.client} onChanged={workspaceDefault.onChanged} /> : null}
  </div>;
}
