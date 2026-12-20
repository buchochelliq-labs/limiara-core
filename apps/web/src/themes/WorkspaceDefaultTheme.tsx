import {useEffect, useMemo, useRef, useState} from 'react';
import {Alert, Button, Select, Skeleton} from '../components/ui';
import {useT} from '../i18n';
import {createWorkspaceSettingsClient, WorkspaceSettingsError, type WorkspaceSettings, type WorkspaceSettingsClient} from '../workspace/settings';
import type {ThemesContribution} from './contributions';
import {ORIGINAL} from './original';

/**
 * The theme just saved as a workspace's default. Saving has the shell read
 * its themes again, which rebuilds the page: the confirmation is handed to
 * the rebuilt page here, once, and only for a few seconds.
 */
const justSaved = new Map<string, {theme: string; at: number}>();
const CONFIRMATION_MS = 10_000;
function takeJustSaved(workspaceId: string): string | null {
  const saved = justSaved.get(workspaceId);
  justSaved.delete(workspaceId);
  return saved && Date.now() - saved.at < CONFIRMATION_MS ? saved.theme : null;
}

/**
 * The workspace's default theme (ADR 0047 §8): the theme members see until
 * they choose their own. Shown to holders of `workspace.settings.manage`;
 * the server checks again. Original is the default's default, so choosing
 * it saves no choice. Theme names are plugin data, shown as text.
 */
export function WorkspaceDefaultTheme({workspaceId, themes, client: given, onChanged}: {workspaceId: string; themes: ThemesContribution; client?: WorkspaceSettingsClient; onChanged: () => void}) {
  const t = useT();
  const client = useMemo(() => given ?? createWorkspaceSettingsClient(workspaceId), [given, workspaceId]);
  const [settings, setSettings] = useState<WorkspaceSettings | null>(null);
  const [load, setLoad] = useState<'loading' | 'ready' | 'failed'>('loading');
  const [theme, setTheme] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  // The label of the theme just saved, kept across the shell's refresh.
  const [saved, setSaved] = useState(() => takeJustSaved(workspaceId) ?? '');
  // The rebuilt page lost the focus that was on Save: put it on this
  // section's heading, beside the confirmation, not at the top of the page.
  const headingRef = useRef<HTMLHeadingElement>(null);
  const rebuilt = useRef(saved !== '');
  useEffect(() => { if (rebuilt.current && load === 'ready') { rebuilt.current = false; headingRef.current?.focus(); } });
  const [attempt, setAttempt] = useState(0);
  const offered = (id: string | null) => id !== null && themes.offered.some(candidate => candidate.id === id);
  const adopt = (value: WorkspaceSettings) => { setSettings(value); setTheme(offered(value.defaultTheme) ? value.defaultTheme ?? '' : ''); };
  useEffect(() => {
    const controller = new AbortController();
    setLoad('loading');
    client.get(controller.signal)
      .then(value => { if (controller.signal.aborted) return; adopt(value); setLoad('ready'); })
      .catch(() => { if (!controller.signal.aborted) setLoad('failed'); });
    return () => controller.abort();
    // `adopt` reads the themes offered when the settings arrive.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, attempt]);

  const heading = <><h2 ref={headingRef} tabIndex={-1}>{t('settings.appearance.default.title')}</h2><p>{t('settings.appearance.default.intro')}</p></>;
  if (load === 'loading') return <section className="appearance-default">{heading}<Skeleton label={t('settings.appearance.default.loading')} lines={2} /></section>;
  if (load === 'failed' || !settings) return <section className="appearance-default">{heading}<Alert variant="danger" title={t('settings.appearance.default.load_failed')} /><Button type="button" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></section>;

  const label = (id: string) => id === '' ? ORIGINAL.label : themes.offered.find(candidate => candidate.id === id)?.label ?? ORIGINAL.label;
  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaved('');
    setError('');
    setSaving(true);
    try {
      const next = await client.setDefaultTheme(theme === '' ? null : theme, settings.version);
      adopt(next);
      setSaved(label(theme));
      justSaved.set(workspaceId, {theme: label(theme), at: Date.now()});
      onChanged();
    } catch (reason) {
      const problem = reason instanceof WorkspaceSettingsError ? reason.problem : 'unavailable';
      if (problem === 'conflict') {
        // Another setting may have changed; read them again so a second
        // save goes against the version that is there now.
        setError(t('settings.appearance.default.conflict'));
        try { adopt(await client.get()); } catch { setLoad('failed'); }
      } else {
        setError(problem === 'invalid' ? t('settings.appearance.default.invalid') : problem === 'denied' ? t('settings.appearance.default.denied') : t('settings.appearance.default.save_failed'));
      }
    } finally {
      setSaving(false);
    }
  };
  const gone = settings.defaultTheme !== null && !offered(settings.defaultTheme);
  return <section className="appearance-default">
    {heading}
    <form onSubmit={event => void submit(event)} noValidate aria-busy={saving || undefined}>
      <div role="status">{saved && <Alert variant="success" role="presentation" title={t('settings.appearance.default.saved', {theme: saved})} />}</div>
      {gone && <p className="appearance__note-line">{t('settings.appearance.default.gone')}</p>}
      <Select label={t('settings.appearance.default.label')} value={theme} error={error || undefined} onChange={event => { setTheme(event.target.value); setSaved(''); }}>
        <option value="">{ORIGINAL.label}</option>
        {themes.offered.map(candidate => <option key={candidate.id} value={candidate.id}>{candidate.label}</option>)}
      </Select>
      <div className="draft-actions"><Button type="submit" loading={saving}>{t('common.save')}</Button></div>
    </form>
  </section>;
}
