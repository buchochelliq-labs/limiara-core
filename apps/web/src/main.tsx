import React, {useCallback, useEffect, useRef, useState} from 'react';
import {createRoot} from 'react-dom/client';
import {UiShowcase} from './showcase/UiShowcase';
import {AppShell} from './shell/AppShell';
import {fixtureUser, loadShellContext, loadWorkspaceNavigation, shellFixture, WorkspaceRequestSequence} from './shell/data';
import type {ShellStatus, ShellViewModel} from './shell/types';
import {ExternalHostApp, ExternalUnavailableApp, isExternalRoutePath, parseExternalRoute} from './external-host/ExternalHostApp';
import {DeviceGate, FEATURES_CHANGED_EVENT} from './device/DeviceGate';
import {inDeviceShell} from './device/session';
import {prepareBrowserDrafts, signOut} from './drafts/runtime';
import {RouteReporter} from './shell/route-context';
import {FilesLocked} from './shell/FilesLocked';
import {HOLD_AFTER_MS, HOLD_MS, HOLD_RETRY_MS, refusalOf, revalidated} from './shell/revalidation';
import {LanguageProvider, prepareLanguage, useT} from './i18n';
// Original's type (ADR 0047 §3), bundled and served from the app's own origin.
import '@fontsource-variable/plus-jakarta-sans/wght.css';
import './styles/global.css';

const debugStatus = import.meta.env.DEV ? new URLSearchParams(window.location.search).get('shell-state') as ShellStatus | null : null;
export const activationRevalidationIntervalMs = 15_000;

function LimiaraApp() {
  const [route, setRoute] = useState(window.location.pathname || '/');
  const [search, setSearch] = useState(window.location.search);
  const [model, setModel] = useState<ShellViewModel>(() => debugStatus ? shellFixture(debugStatus) : shellFixture('loading'));
  const modelRef = useRef(model);
  const [announcement, setAnnouncement] = useState('');
  const [reloadKey, setReloadKey] = useState(0);
  const requestSequence = useRef(new WorkspaceRequestSequence());
  /** The read of the features again that is out now. */
  const rereading = useRef<AbortController | undefined>(undefined);
  /**
   * While the features cannot be read, for now: how long the pages were held
   * with the app in front, up to `since` when it is there now, and how often
   * it was tried. `deadline` ends it, whether or not a read is still out.
   */
  const held = useRef<{spent: number; since?: number; tried: number; retry?: number; deadline?: number} | undefined>(undefined);
  const [filesLocked, setFilesLocked] = useState(false);
  const t = useT();
  const tRef = useRef(t);
  tRef.current = t;

  const commitModel = useCallback((next: ShellViewModel) => {
    modelRef.current = next;
    setModel(next);
  }, []);

  const release = useCallback(() => {
    window.clearTimeout(held.current?.retry);
    window.clearTimeout(held.current?.deadline);
    held.current = undefined;
    setFilesLocked(false);
  }, []);
  /** Takes the pages away: their features were refused, or could not be read for too long. */
  const giveUp = useCallback((status: 'denied' | 'error') => {
    release();
    const {workspaces, activeWorkspaceId, user} = modelRef.current;
    commitModel({status, workspaces, activeWorkspaceId, navigation: [], permissions: [], activationRevision: '', user, message: status === 'denied' ? 'denied' : 'revalidate-failed'});
  }, [commitModel, release]);
  /** Counts the held time while the app is in front. Away from it the page's own code may stand still. */
  const count = useCallback(() => {
    const holding = held.current;
    if (!holding) return;
    if (document.visibilityState === 'visible') {
      if (holding.since !== undefined) return;
      holding.since = Date.now();
      holding.deadline = window.setTimeout(() => giveUp('error'), HOLD_MS - holding.spent);
      return;
    }
    window.clearTimeout(holding.retry);
    window.clearTimeout(holding.deadline);
    if (holding.since !== undefined) holding.spent = Math.min(HOLD_MS, holding.spent + Date.now() - holding.since);
    holding.since = undefined;
    holding.tried = 0;
  }, [giveUp]);
  const revalidateLater = useRef<() => void>(() => undefined);
  /** Whether the pages stay through this refusal. One deadline holds for all the reads until one succeeds. */
  const startHold = useCallback(() => {
    const {status} = modelRef.current;
    if (status !== 'ready' && status !== 'empty') return undefined;
    held.current ??= {spent: 0, tried: 0};
    count();
    return held.current;
  }, [count]);
  const hold = useCallback((reason: unknown): boolean => {
    const refusal = refusalOf(reason);
    const holding = refusal === 'final' ? undefined : startHold();
    if (!holding) return false;
    if (document.visibilityState === 'visible') {
      window.clearTimeout(holding.retry);
      holding.retry = window.setTimeout(() => revalidateLater.current(), HOLD_RETRY_MS[holding.tried] ?? HOLD_RETRY_MS[HOLD_RETRY_MS.length - 1]);
      holding.tried += 1;
    }
    // Only a read that succeeds says that the files are open again.
    if (refusal === 'locked') setFilesLocked(true);
    return true;
  }, [startHold]);

  const loadNavigation = useCallback(async (workspaceId: string, baseModel: Pick<ShellViewModel, 'workspaces' | 'user'>, announce = false) => {
    const sequence = requestSequence.current.begin();
    rereading.current?.abort();
    rereading.current = undefined;
    release();
    commitModel({status: 'loading', workspaces: baseModel.workspaces, activeWorkspaceId: workspaceId, navigation: [], permissions: [], activationRevision: '', user: baseModel.user});
    try {
      const {navigation, permissions, revision, routeContext, syncConflicts, drafts, apps, guidedCreates, themes} = await loadWorkspaceNavigation(workspaceId);
      if (!requestSequence.current.isCurrent(sequence)) return;
      const workspace = baseModel.workspaces.find(item => item.id === workspaceId);
      commitModel({status: navigation.length ? 'ready' : 'empty', workspaces: baseModel.workspaces, activeWorkspaceId: workspaceId, navigation, permissions, activationRevision: revision, user: baseModel.user, message: navigation.length ? undefined : 'no-features', routeContext, syncConflicts, drafts, apps, guidedCreates, themes});
      if (announce) setAnnouncement(tRef.current('shell.announce.workspace_loaded', {workspace: workspace?.name ?? tRef.current('shell.breadcrumb.workspace'), count: navigation.length}));
    } catch (reason) {
      if (!requestSequence.current.isCurrent(sequence)) return;
      const status = (reason as {status?: number}).status === 403 ? 'denied' : 'error';
      commitModel({status, workspaces: baseModel.workspaces, activeWorkspaceId: workspaceId, navigation: [], permissions: [], activationRevision: '', user: baseModel.user, message: status === 'denied' ? 'denied' : 'load-failed'});
    }
  }, [commitModel, release]);

  const revalidateActivation = useCallback(async () => {
    const current = modelRef.current;
    if (!current.activeWorkspaceId || current.status === 'loading' || rereading.current) return;
    const workspaceId = current.activeWorkspaceId;
    const sequence = requestSequence.current.begin();
    const reading = new AbortController();
    rereading.current = reading;
    // Slow is not failed: the read goes on, and its success ends the hold.
    const slow = window.setTimeout(() => { startHold(); }, HOLD_AFTER_MS);
    try {
      const {navigation, permissions, revision, routeContext, syncConflicts, drafts, apps, guidedCreates, themes} = await loadWorkspaceNavigation(workspaceId, reading.signal);
      if (!requestSequence.current.isCurrent(sequence)) return;
      const latest = modelRef.current;
      if (latest.activeWorkspaceId !== workspaceId) return;
      release();
      const change = revalidated(latest, {revision, themes});
      if (change === 'same') return;
      // Only the default theme: the page stays, and so does what is in it.
      if (change === 'themes') { commitModel({...latest, themes}); return; }
      const workspace = latest.workspaces.find(item => item.id === workspaceId);
      commitModel({status: navigation.length ? 'ready' : 'empty', workspaces: latest.workspaces, activeWorkspaceId: workspaceId, navigation, permissions, activationRevision: revision, user: latest.user, message: navigation.length ? undefined : 'no-features', routeContext, syncConflicts, drafts, apps, guidedCreates, themes});
      setAnnouncement(tRef.current('shell.announce.workspace_refreshed', {workspace: workspace?.name ?? tRef.current('shell.breadcrumb.workspace')}));
    } catch (reason) {
      if (!requestSequence.current.isCurrent(sequence)) return;
      const latest = modelRef.current;
      if (latest.activeWorkspaceId !== workspaceId || hold(reason)) return;
      giveUp((reason as {status?: number}).status === 403 ? 'denied' : 'error');
    } finally {
      window.clearTimeout(slow);
      if (rereading.current === reading) rereading.current = undefined;
    }
  }, [commitModel, giveUp, hold, release, startHold]);

  useEffect(() => {
    if (debugStatus) return;
    const controller = new AbortController();
    commitModel(shellFixture('loading'));
    loadShellContext(controller.signal).then(async context => {
      if (controller.signal.aborted) return;
      // Another member's drafts, and drafts of workspaces this member left, go before anything renders (ADR 0036 §11).
      // The device app keeps drafts in its replica, never in the web view's storage.
      if (!inDeviceShell()) await prepareBrowserDrafts(context.user.id, context.workspaces.map(workspace => workspace.id));
      if (controller.signal.aborted) return;
      const activeWorkspaceId = context.workspaces[0]?.id ?? '';
      if (!activeWorkspaceId) {
        commitModel({status: 'empty', workspaces: [], activeWorkspaceId: '', navigation: [], permissions: [], activationRevision: '', user: context.user, message: 'no-workspaces'});
        return;
      }
      void loadNavigation(activeWorkspaceId, context);
    }).catch(reason => {
      if (controller.signal.aborted) return;
      commitModel({...shellFixture((reason as {status?: number}).status === 403 ? 'denied' : 'error'), workspaces: [], activeWorkspaceId: '', user: fixtureUser});
    });
    return () => controller.abort();
  }, [commitModel, loadNavigation, reloadKey]);

  useEffect(() => {
    if (debugStatus) return;
    const refresh = () => { void revalidateActivation(); };
    revalidateLater.current = refresh;
    const refreshWhenVisible = () => {
      count();
      if (document.visibilityState !== 'visible') return;
      // One that was out when the app left may never be answered.
      requestSequence.current.begin();
      rereading.current?.abort();
      rereading.current = undefined;
      refresh();
    };
    window.addEventListener('focus', refresh);
    window.addEventListener(FEATURES_CHANGED_EVENT, refresh);
    document.addEventListener('visibilitychange', refreshWhenVisible);
    const interval = window.setInterval(refresh, activationRevalidationIntervalMs);
    const sequence = requestSequence.current;
    return () => {
      // A read still out starts nothing when it ends.
      sequence.begin();
      rereading.current?.abort();
      rereading.current = undefined;
      window.removeEventListener('focus', refresh);
      window.removeEventListener(FEATURES_CHANGED_EVENT, refresh);
      document.removeEventListener('visibilitychange', refreshWhenVisible);
      window.clearInterval(interval);
      release();
    };
  }, [count, release, revalidateActivation]);

  // Only a host whose contributions ask for route messages gets them
  // (ADR 0034 §9): the pattern's name and ids, never the address. When the
  // shell stops showing a workspace page (no features left, or navigation
  // that could not be loaded), a host that was told one is told `other`.
  const routeReporter = useRef(new RouteReporter());
  useEffect(() => {
    if (!model.routeContext || model.status !== 'ready' || !model.activeWorkspaceId) {
      routeReporter.current.leave();
      return;
    }
    routeReporter.current.report(model.activeWorkspaceId, route);
  }, [model.routeContext, model.status, model.activeWorkspaceId, route]);

  useEffect(() => {
    const syncRoute = () => {
      setRoute(window.location.pathname || '/');
      setSearch(window.location.search);
    };
    window.addEventListener('popstate', syncRoute);
    return () => window.removeEventListener('popstate', syncRoute);
  }, []);

  const navigate = (nextRoute: string, options?: {replace?: boolean}) => {
    const next = new URL(nextRoute, window.location.origin);
    const current = `${window.location.pathname}${window.location.search}`;
    if (`${next.pathname}${next.search}` === current) return;
    if (options?.replace) window.history.replaceState({}, '', nextRoute);
    else window.history.pushState({}, '', nextRoute);
    setRoute(next.pathname || '/');
    setSearch(next.search);
  };

  const changeWorkspace = (workspaceId: string) => {
    if (debugStatus || workspaceId === model.activeWorkspaceId) return;
    setAnnouncement(t('shell.announce.switching_workspace'));
    void loadNavigation(workspaceId, model, true);
  };

  // Sign-out clears this member's drafts, then revokes the session and the browser's draft key (ADR 0036 §11).
  // The device app signs out through its own gate.
  const onSignOut = inDeviceShell() || debugStatus ? undefined : () => { void signOut(model.user.id); };
  return <><FilesLocked locked={filesLocked} /><AppShell model={model} route={route} search={search} announcement={announcement} onNavigate={navigate} onWorkspaceChange={changeWorkspace} onRetry={() => setReloadKey(value => value + 1)} onSignOut={onSignOut} /></>;
}

const showDevelopmentShowcase = import.meta.env.DEV && window.location.pathname === '/__ui';
const externalRoute = parseExternalRoute(window.location.pathname);
const malformedExternalRoute = !externalRoute && isExternalRoutePath(window.location.pathname);
// In the native device shell the workspace opens only after the app signs
// in (ADR 0029); its gate shows sign-in, the first sync and the lease.
const workspaceApp = inDeviceShell() ? <DeviceGate><LimiaraApp /></DeviceGate> : <LimiaraApp />;
// The external host keeps its own colour schemes, not the shell's theme (tokens.css).
if (externalRoute || malformedExternalRoute) document.documentElement.dataset.host = 'external';
const root = createRoot(document.getElementById('root')!);
// The external host keeps its own copy for now (docs/roadmap/README.md);
// the workspace app resolves its language and loads that catalogue before
// it first renders, so it never flashes another (ADR 0042 §1, §3).
if (showDevelopmentShowcase) root.render(<UiShowcase />);
else if (externalRoute) root.render(<ExternalHostApp route={externalRoute} />);
else if (malformedExternalRoute) root.render(<ExternalUnavailableApp host={window.location.pathname.startsWith('/portal') ? 'portal' : 'public-form'} />);
else void prepareLanguage().then(initial => root.render(<LanguageProvider initial={initial}>{workspaceApp}</LanguageProvider>));
