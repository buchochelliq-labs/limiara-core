import React, {useCallback, useEffect, useRef, useState} from 'react';
import {createRoot} from 'react-dom/client';
import {UiShowcase} from './showcase/UiShowcase';
import {AppShell} from './shell/AppShell';
import {fixtureUser, loadShellContext, loadWorkspaceNavigation, shellFixture, type WorkspaceActivation} from './shell/data';
import type {ShellStatus, ShellViewModel} from './shell/types';
import {ExternalHostApp, ExternalUnavailableApp, isExternalRoutePath, parseExternalRoute} from './external-host/ExternalHostApp';
import {DeviceGate, FEATURES_CHANGED_EVENT} from './device/DeviceGate';
import {inDeviceShell} from './device/session';
import {prepareBrowserDrafts, signOut} from './drafts/runtime';
import {RouteReporter} from './shell/route-context';
import {FilesLocked} from './shell/FilesLocked';
import {FeatureReads, REREAD_EVERY_MS} from './shell/featureReads';
import {refusalOf, revalidated} from './shell/revalidation';
import {forgetUnanswered} from './today/unanswered';
import {forgetWays} from './today/ways';
import {LanguageProvider, prepareLanguage, useLanguage, useT} from './i18n';
// Original's type (ADR 0047 §3), bundled and served from the app's own origin.
import '@fontsource-variable/plus-jakarta-sans/wght.css';
import './styles/global.css';

const debugStatus = import.meta.env.DEV ? new URLSearchParams(window.location.search).get('shell-state') as ShellStatus | null : null;

function LimiaraApp() {
  const [route, setRoute] = useState(window.location.pathname || '/');
  const [search, setSearch] = useState(window.location.search);
  const [model, setModel] = useState<ShellViewModel>(() => debugStatus ? shellFixture(debugStatus) : shellFixture('loading'));
  const modelRef = useRef(model);
  const [announcement, setAnnouncement] = useState('');
  const [reloadKey, setReloadKey] = useState(0);
  const [filesLocked, setFilesLocked] = useState(false);
  const t = useT();
  const tRef = useRef(t);
  tRef.current = t;
  const {language} = useLanguage();

  const commitModel = useCallback((next: ShellViewModel) => {
    modelRef.current = next;
    setModel(next);
  }, []);

  /** What to say once the workspace that is opening has loaded; only for a switch the member made. */
  const announceLoaded = useRef(false);
  const [reads] = useState(() => new FeatureReads<WorkspaceActivation>({
    read: loadWorkspaceNavigation,
    inFront: () => document.visibilityState === 'visible',
    answered: ({navigation, permissions, revision, routeContext, syncConflicts, drafts, apps, guidedCreates, themes}, first) => {
      const latest = modelRef.current;
      const change = first ? 'revision' : revalidated(latest, {revision, themes});
      if (change === 'same') return;
      // Only the default theme: the page stays, and so does what is in it.
      if (change === 'themes') { commitModel({...latest, themes}); return; }
      commitModel({status: navigation.length ? 'ready' : 'empty', workspaces: latest.workspaces, activeWorkspaceId: latest.activeWorkspaceId, navigation, permissions, activationRevision: revision, user: latest.user, message: navigation.length ? undefined : 'no-features', routeContext, syncConflicts, drafts, apps, guidedCreates, themes});
      const workspace = latest.workspaces.find(item => item.id === latest.activeWorkspaceId)?.name ?? tRef.current('shell.breadcrumb.workspace');
      if (!first) setAnnouncement(tRef.current('shell.announce.workspace_refreshed', {workspace}));
      else if (announceLoaded.current) setAnnouncement(tRef.current('shell.announce.workspace_loaded', {workspace, count: navigation.length}));
    },
    gone: (reason, first) => {
      const {workspaces, activeWorkspaceId, user} = modelRef.current;
      const status = (reason as {status?: number} | undefined)?.status === 403 ? 'denied' : 'error';
      commitModel({status, workspaces, activeWorkspaceId, navigation: [], permissions: [], activationRevision: '', user, message: status === 'denied' ? 'denied' : first ? 'load-failed' : 'revalidate-failed'});
    },
    locked: setFilesLocked,
  }));

  const loadNavigation = useCallback((workspaceId: string, baseModel: Pick<ShellViewModel, 'workspaces' | 'user'>, announce = false) => {
    announceLoaded.current = announce;
    commitModel({status: 'loading', workspaces: baseModel.workspaces, activeWorkspaceId: workspaceId, navigation: [], permissions: [], activationRevision: '', user: baseModel.user});
    reads.open(workspaceId);
  }, [commitModel, reads]);

  useEffect(() => {
    if (debugStatus) return;
    const controller = new AbortController();
    /** Set after a failure that may pass, until the member and their workspaces are asked for again. */
    let waiting: number | undefined;
    commitModel(shellFixture('loading'));
    const load = () => {
      window.clearTimeout(waiting);
      waiting = undefined;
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
        loadNavigation(activeWorkspaceId, context);
      }).catch(reason => {
        if (controller.signal.aborted) return;
        commitModel({...shellFixture((reason as {status?: number}).status === 403 ? 'denied' : 'error'), workspaces: [], activeWorkspaceId: '', user: fixtureUser});
        if (refusalOf(reason) !== 'final') waiting = window.setTimeout(load, REREAD_EVERY_MS);
      });
    };
    const back = () => { if (waiting !== undefined && document.visibilityState === 'visible') load(); };
    load();
    window.addEventListener('focus', back);
    document.addEventListener('visibilitychange', back);
    return () => {
      controller.abort();
      window.clearTimeout(waiting);
      window.removeEventListener('focus', back);
      document.removeEventListener('visibilitychange', back);
      reads.stop();
    };
  }, [commitModel, loadNavigation, reads, reloadKey]);

  useEffect(() => {
    if (debugStatus) return;
    const again = () => reads.again();
    const moved = () => reads.moved();
    window.addEventListener('focus', again);
    window.addEventListener(FEATURES_CHANGED_EVENT, again);
    document.addEventListener('visibilitychange', moved);
    return () => {
      window.removeEventListener('focus', again);
      window.removeEventListener(FEATURES_CHANGED_EVENT, again);
      document.removeEventListener('visibilitychange', moved);
    };
  }, [reads]);

  // The names the features carry are in the language they were read in
  // (ADR 0042 §4): in another, they are read again and the pages rebuilt.
  const readIn = useRef(language);
  useEffect(() => {
    if (readIn.current === language) return;
    readIn.current = language;
    if (!debugStatus) reads.renew();
  }, [language, reads]);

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
    // What was sent without an answer is remembered for the open workspace only.
    forgetUnanswered();
    forgetWays();
    loadNavigation(workspaceId, model, true);
  };

  // Sign-out clears this member's drafts, then revokes the session and the browser's draft key (ADR 0036 §11).
  // The device app signs out through its own gate.
  const onSignOut = inDeviceShell() || debugStatus ? undefined : () => { forgetUnanswered(); forgetWays(); void signOut(model.user.id); };
  return <FilesLocked locked={filesLocked}><AppShell model={model} route={route} search={search} announcement={announcement} onNavigate={navigate} onWorkspaceChange={changeWorkspace} onRetry={() => setReloadKey(value => value + 1)} onSignOut={onSignOut} /></FilesLocked>;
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
