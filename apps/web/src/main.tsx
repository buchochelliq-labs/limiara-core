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
import {revalidated} from './shell/revalidation';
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
  const revalidationInFlight = useRef(false);
  const t = useT();
  const tRef = useRef(t);
  tRef.current = t;

  const commitModel = useCallback((next: ShellViewModel) => {
    modelRef.current = next;
    setModel(next);
  }, []);

  const loadNavigation = useCallback(async (workspaceId: string, baseModel: Pick<ShellViewModel, 'workspaces' | 'user'>, announce = false) => {
    const sequence = requestSequence.current.begin();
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
  }, [commitModel]);

  const revalidateActivation = useCallback(async () => {
    const current = modelRef.current;
    if (!current.activeWorkspaceId || current.status === 'loading' || revalidationInFlight.current) return;
    const workspaceId = current.activeWorkspaceId;
    const sequence = requestSequence.current.begin();
    revalidationInFlight.current = true;
    try {
      const {navigation, permissions, revision, routeContext, syncConflicts, drafts, apps, guidedCreates, themes} = await loadWorkspaceNavigation(workspaceId);
      if (!requestSequence.current.isCurrent(sequence)) return;
      const latest = modelRef.current;
      if (latest.activeWorkspaceId !== workspaceId) return;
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
      if (latest.activeWorkspaceId !== workspaceId) return;
      const status = (reason as {status?: number}).status === 403 ? 'denied' : 'error';
      commitModel({status, workspaces: latest.workspaces, activeWorkspaceId: workspaceId, navigation: [], permissions: [], activationRevision: '', user: latest.user, message: status === 'denied' ? 'denied' : 'revalidate-failed'});
    } finally {
      revalidationInFlight.current = false;
    }
  }, [commitModel]);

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
    const refreshWhenVisible = () => {
      if (document.visibilityState === 'visible') refresh();
    };
    window.addEventListener('focus', refresh);
    window.addEventListener(FEATURES_CHANGED_EVENT, refresh);
    document.addEventListener('visibilitychange', refreshWhenVisible);
    const interval = window.setInterval(refresh, activationRevalidationIntervalMs);
    return () => {
      window.removeEventListener('focus', refresh);
      window.removeEventListener(FEATURES_CHANGED_EVENT, refresh);
      document.removeEventListener('visibilitychange', refreshWhenVisible);
      window.clearInterval(interval);
    };
  }, [revalidateActivation]);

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
  return <AppShell model={model} route={route} search={search} announcement={announcement} onNavigate={navigate} onWorkspaceChange={changeWorkspace} onRetry={() => setReloadKey(value => value + 1)} onSignOut={onSignOut} />;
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
