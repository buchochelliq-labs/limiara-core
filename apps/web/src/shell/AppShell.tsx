import React, {lazy, Suspense, useEffect, useId, useMemo, useRef, useState} from 'react';
import {
  ArrowRight,
  Buildings,
  CaretDown,
  Gear,
  House,
  List,
  MagnifyingGlass,
  Note,
  Question,
  SignOut,
  Trash,
  UserCircle,
  X,
} from '@phosphor-icons/react';
import {Alert, Avatar, Button, EmptyState, IconButton, Skeleton} from '../components/ui';
import {useResponsiveFormFactor} from '../hooks/useResponsiveFormFactor';
import {PeopleDirectory} from '../contacts/PeopleDirectory';
import {PersonForm} from '../contacts/PersonForm';
import {PersonDetail} from '../contacts/PersonDetail';
import {OrganisationDirectory} from '../contacts/OrganisationDirectory';
import {OrganisationDetail} from '../contacts/OrganisationDetail';
import type {ContactsClient} from '../contacts/api';
import {readForcedState, resolveContactsClient} from '../contacts/client';
import type {PeopleDirectoryState} from '../contacts/people-directory-metadata';
import type {PersonDetailState} from '../contacts/person-detail-metadata';
import brandMark from '../assets/limiara-mark.svg';
import {AppLauncher} from './AppLauncher';
import {AppSwitcher, DrawerApps, useAppText} from './AppSwitcher';
import {activeAppItem, appForRoute, appListingObject, defaultApp, memberDefaultApp, readAppChoice, shellApps, writeAppChoice, writeOpeningApp, type AppChoices, type ShellApp} from './apps';
import {activeContributionFor, featuresWithOwnBin, movedRoute} from './navigation';
export {activeContributionFor} from './navigation';
import {ObjectGlyph, ObjectTile} from './ObjectIcon';
import {TabBar, useTabBar, type TabBarState} from './TabBar';
import {MoreTab} from './MoreTab';
import {EditTabsSetting} from './EditTabs';
import {moreRoute} from './tabLayout';
import type {AppCardContribution, NavigationContribution, ShellMessage, ShellViewModel} from './types';
import {quote, useT, type MessageId} from '../i18n';
import {LanguageSettingsPage, languageSettingsRoute} from './LanguageSettings';
import {OpeningAppSettingsPage, openingAppSettingsRoute, type OpeningApp} from './OpeningAppSettings';
import {AboutPage, aboutRoute} from './About';
import {AppearanceSettingsPage, appearanceSettingsRoute} from './AppearanceSettings';
import {BatterySettingsPage, batterySettingsRoute} from './BatterySettings';
import {ArrivalSettingsPage, arrivalSettingsRoute, useArrivalState} from './ArrivalSettings';
import {ArrivalPromptWatcher} from './ArrivalPrompt';
import {NavigationSettingsPage, navigationSettingsRoute, useNavigationApps, useWays} from './NavigationSettings';
import {DirectionsProvider} from '../objects/Directions';
import {ActivitySettingsPage, activitySettingsRoute, useActivityState} from './ActivitySettings';
import {ActivityWatcher} from './ActivityWatcher';
import {ReminderSettingsPage, reminderSettingsRoute, useReminderState} from './ReminderSettings';
import {ReminderWatcher} from './ReminderWatcher';
import {DeviceMenuExit, DeviceMenuSection, useDeviceMenu} from '../device/DeviceMenu';
import {AppearanceProvider} from '../themes/AppearanceProvider';
import {themesFromApi} from '../themes/contributions';
import {createAppearanceClient, workspaceKeepsAppearance} from '../themes/server';
import './app-shell.css';
import {resolveUsersClient, type UsersClient} from '../users/api';
import {resolveDevicesClient, type DevicesClient} from '../devices/api';
import {DevicesPage, devicesRoute} from '../devices/DevicesPage';
import {createWorkspaceCardsApiClient, resolveDashboardCardsClient, type DashboardCardsClient, type WorkspaceCardsClient} from '../today/api';
import {TodayCards, type PersonalWidgetsManagement, type WorkspaceCardsManagement} from '../today/TodayCards';
import {createPersonalWidgetsApiClient, type PersonalWidgetsClient} from '../today/widgets';
import {FEATURES_CHANGED_EVENT} from '../device/DeviceGate';
import {DeviceEnergyPage, deviceEnergyRoute} from '../devices/DeviceEnergyPage';
import {energyReadPermission, resolveSharedEnergyClient, type SharedEnergyClient} from '../devices/energy';
import {currentWorkspaceAddress, inDeviceShell} from '../device/session';
import {UserRecordPage} from '../users/UserRecordPage';
import {resolveObjectsClient, type ObjectsClient} from '../objects/api';
import {captureScreens} from '../objects/files/capture';
import {createFilesClient} from '../objects/files/client';
import {FilesContext} from '../objects/files/context';
import {NewRecordPage, ObjectHome, ObjectRecordPage, recordRoute} from '../objects/ObjectPages';
import {ObjectManager, ObjectManagerDetail, objectManagerRoute} from '../objects/ObjectManager';
import {MembersPage, membersRoute} from '../objects/MembersPage';
import {QueryConsole, queryRoute} from '../objects/QueryConsole';
import {ReportsPage, reportsRoute} from '../objects/Reports';
import {GlobalSearch, SearchResultsPage, searchRoute} from '../objects/GlobalSearch';
import {GlobalNew} from '../objects/GlobalNew';
import {GuidedCreatesContext} from '../objects/guidedContext';
import {DraftsContext, createDraftRuntime, type DraftRuntime} from '../drafts/runtime';
import {useDraftList} from '../drafts/lists';
import {DraftsPage, draftsRoute} from '../drafts/DraftsPage';
import {createConflictsApiClient, type ConflictsClient} from '../conflicts/api';
import {ConflictsProvider, conflictsRoute} from '../conflicts/context';
import {RecycleBinRemovalNotice} from '../objects/RecycleBinRemovalNotice';
import {createRemovalClient} from '../objects/removal';
import {RecycleBinPage} from '../objects/RecycleBin';
import {movedBinRoute, recycleBinRoute} from '../objects/binRoute';
import type {Stay} from '../objects/stay';
import {OnlyHereContext, useOnlyHere} from './onlyHere';
import {useOffersRecycleBin} from './useOffersRecycleBin';
import {useStay} from './useStay';
import {ConflictsNotice, ConflictsPage} from '../conflicts/ConflictsPage';
import {DraftSettingsPage, draftSettingsRoute} from '../drafts/DraftSettingsPage';
import {TimeZoneSettingsPage, timeZoneSettingsRoute} from '../workspace/TimeZoneSettingsPage';
import {AddressLookupSettingsPage, addressLookupSettingsRoute} from '../workspace/AddressLookupSettingsPage';
import {AddToContactsSettingsPage, addToContactsSettingsRoute} from '../workspace/AddToContactsSettingsPage';
import {AddressLookupContext} from '../workspace/AddressFinder';
import {createAddressLookupClient} from '../workspace/addressLookup';
import {contactsExportManagePermission, createWorkspaceSettingsClient, mapsSettingsManagePermission} from '../workspace/settings';
import type {DraftsContribution} from '../drafts/types';

type AppShellProps = {
  model: ShellViewModel;
  route: string;
  search?: string;
  announcement?: string;
  /** `replace` swaps the current history entry instead of adding one, for redirects. */
  onNavigate: (route: string, options?: {replace?: boolean}) => void;
  onWorkspaceChange: (workspaceId: string) => void;
  onRetry: () => void;
  /** Contacts data access for the active workspace; resolved from the workspace when omitted. */
  contactsClient?: ContactsClient;
  /** Workspace user records; resolved from the workspace when omitted. */
  usersClient?: UsersClient;
  devicesClient?: DevicesClient;
  deviceEnergyClient?: SharedEnergyClient;
  /** Workspace objects (ADR 0015); resolved from the workspace when omitted. */
  objectsClient?: ObjectsClient;
  /** The cards of an app's Today home (ADR 0041 §5); resolved from the workspace when omitted. */
  dashboardCardsClient?: DashboardCardsClient;
  /** Adds and removes the workspace's report cards on an app's Today; resolved from the workspace when omitted, and never offered in the device app. */
  workspaceCardsClient?: WorkspaceCardsClient;
  /** The member's own widgets; the workspace's routes by default. */
  personalWidgetsClient?: PersonalWidgetsClient;
  /** The host's sync conflicts, for tests; otherwise the bridge's, where the contributions offer them. */
  conflictsClient?: ConflictsClient;
  /** Signs out; without it the menu item is shown disabled. */
  onSignOut?: () => void;
  /** A ready draft runtime, for tests; otherwise built from the model's `drafts` block. */
  draftRuntime?: DraftRuntime | null;
};

/** Sweeps expired drafts hourly while the shell is open (ADR 0036 §9). */
const DRAFT_SWEEP_INTERVAL_MS = 60 * 60 * 1000;

/**
 * The workspace's draft runtime (ADR 0036 §3), from the host's `drafts`
 * contribution: none without one. It sweeps expired drafts when it starts,
 * when the workspace changes and hourly.
 */
function useDraftRuntime(contribution: DraftsContribution | null | undefined, member: string, workspace: string, ready: boolean): DraftRuntime | null {
  const [runtime, setRuntime] = useState<DraftRuntime | null>(null);
  const scope = useRef('');
  const store = contribution?.store;
  const expiryDays = contribution?.expiryDays;
  const maxDrafts = contribution?.maxDrafts;
  const maxBytes = contribution?.maxBytes;
  useEffect(() => {
    // Another member or workspace never sees the previous one's store, not even briefly;
    // a changed expiry keeps the current store until the new one is ready.
    if (scope.current !== `${member}/${workspace}` || !ready || !store) setRuntime(null);
    scope.current = `${member}/${workspace}`;
    if (!ready || !store || expiryDays === undefined || maxDrafts === undefined || maxBytes === undefined || !member || !workspace) return;
    let cancelled = false;
    let interval: number | undefined;
    createDraftRuntime({contribution: {store, expiryDays, maxDrafts, maxBytes}, member, workspace}).then(next => {
      if (cancelled) return;
      setRuntime(next);
      if (next?.status !== 'ready') return;
      const sweep = () => { void next.store.sweep(expiryDays).catch(() => undefined); };
      sweep();
      interval = window.setInterval(sweep, DRAFT_SWEEP_INTERVAL_MS);
    }).catch(() => undefined);
    return () => { cancelled = true; if (interval !== undefined) window.clearInterval(interval); };
  }, [ready, store, expiryDays, maxDrafts, maxBytes, member, workspace]);
  return runtime;
}

const writeStates = new Set(['ready', 'denied', 'error', 'duplicate', 'conflict']);
const peopleStates = new Set<PeopleDirectoryState>(['ready', 'loading', 'empty', 'denied', 'error', 'disabled', 'archived']);
const detailStates = new Set<PersonDetailState>(['ready', 'loading', 'missing', 'denied', 'error', 'archived', 'version-changed', 'disabled', 'workspace-changed']);

export function workspaceStateKey(model: Pick<ShellViewModel, 'activeWorkspaceId' | 'activationRevision'>) {
  return `${model.activeWorkspaceId}:${model.activationRevision}`;
}

function NavLink({label, route, active, icon, onNavigate}: {label: string; route: string; active: boolean; icon: React.ReactNode; onNavigate: (route: string) => void}) {
  return <a href={route} className="shell-nav__link" aria-current={active ? 'page' : undefined} onClick={event => { event.preventDefault(); onNavigate(route); }}>
    <span className="shell-nav__icon">{icon}</span>
    <span className="shell-nav__caption" aria-hidden="true">{label}</span>
    <span className="shell-nav__label">{label}</span>
  </a>;
}

/**
 * The current app's items as navigation entries (ADR 0041 §6): an object's
 * view is named after the object, and the reports page in the member's
 * language. Labels are inert text from the host.
 */
/** What an app item opens, for its caption on the app's home. */
function appItemKind(item: ShellApp['items'][number] | undefined): string {
  if (!item) return 'object';
  if (item.kind !== 'object') return item.kind;
  return item.view === 'board' || item.view === 'calendar' ? item.view : 'object';
}

function useAppNavigation(app: ShellApp | undefined, navigation: readonly NavigationContribution[]): NavigationContribution[] {
  const t = useT();
  return useMemo(() => {
    if (!app || app.allFeatures) return [...navigation];
    return app.items.map(item => ({
      id: item.id,
      route: item.route,
      label: item.kind === 'reports' ? t('shell.title.reports') : item.view ? t('shell.apps.item_view', {view: item.view, objects: item.label}) : item.label,
      icon: item.kind === 'object' ? 'cube' : 'reports',
    }));
  }, [app, navigation, t]);
}

function ShellNavigation({model, route, search = '', app, offersBin, onNavigate, mobile = false}: Pick<AppShellProps, 'model' | 'route' | 'search' | 'onNavigate'> & {offersBin: boolean; app?: ShellApp; mobile?: boolean}) {
  const t = useT();
  const text = useAppText();
  const items = useAppNavigation(app, model.navigation);
  const inApp = app !== undefined && !app.allFeatures;
  const activeId = inApp ? activeAppItem(app, route, search)?.id : activeContributionFor(model.navigation, route)?.id;
  // It belongs with the workspace, beside Settings, whichever app is open (ADR 0056 §2).
  const recycleBin = offersBin && <NavLink label={t('recycle_bin.open')} route={recycleBinRoute()} active={route === recycleBinRoute()} icon={<Trash aria-hidden="true" />} onNavigate={onNavigate} />;
  return <nav className={mobile ? 'mobile-nav density-fixed' : 'shell-nav'} aria-label={t('shell.nav.primary')}>
    {!mobile && !inApp && <AppLauncher apps={model.navigation} route={route} onNavigate={onNavigate} />}
    {mobile && app && inApp && <p className="mobile-nav__app" id="mobile-nav-app">{text.label(app)}</p>}
    <NavLink label={t('shell.nav.home')} route="/" active={route === '/'} icon={<House aria-hidden="true" />} onNavigate={onNavigate} />
    {items.map(item => <NavLink key={item.id} label={item.label} route={item.route} active={activeId === item.id} icon={<ObjectGlyph icon={item.icon} />} onNavigate={onNavigate} />)}
    {mobile
      ? <>{recycleBin}<NavLink label={t('shell.nav.settings')} route="/settings" active={route === '/settings' || route.startsWith('/settings/')} icon={<Gear aria-hidden="true" />} onNavigate={onNavigate} /></>
      : <div className="shell-nav__bottom">{recycleBin}<NavLink label={t('shell.nav.settings')} route="/settings" active={route === '/settings' || route.startsWith('/settings/')} icon={<Gear aria-hidden="true" />} onNavigate={onNavigate} /></div>}
  </nav>;
}

/** Languages turn to their evening greeting at different hours, so 18:00 to 20:00 is a part of its own and each catalogue says which greeting it takes. */
function partOfDay(now: Date): 'morning' | 'afternoon' | 'early_evening' | 'evening' {
  const hour = now.getHours();
  return hour < 12 ? 'morning' : hour < 18 ? 'afternoon' : hour < 20 ? 'early_evening' : 'evening';
}

/** The shell's text for each reason it shows no features (ADR 0042 §3). */
const shellMessageIds: Record<ShellMessage, MessageId> = {
  'no-features': 'shell.state.no_features',
  'no-workspaces': 'shell.state.no_workspaces',
  denied: 'shell.state.denied',
  'load-failed': 'shell.state.load_failed',
  'revalidate-failed': 'shell.state.revalidate_failed',
};

/** What an app's Today home reads its cards with. */
type TodaySources = {
  cards: DashboardCardsClient;
  describe: ObjectsClient['describe'];
  userName: (id: string) => Promise<string | undefined>;
  /** For members who manage reports on the server: adding the workspace's report cards to an app. */
  manage?: Omit<WorkspaceCardsManagement, 'appId'>;
  /** Making the member's own widgets on an app (ADR 0048 §4, §5). */
  widgets?: Omit<PersonalWidgetsManagement, 'appId'>;
};

/** Images that could not be saved in the background (ADR 0055): in a development build only (`captureScreens`; written out, so that a release build leaves the import out). */
const RefusedImages = import.meta.env.MODE !== 'production' ? lazy(() => import('../objects/files/RefusedImages')) : null;

const noCards: readonly AppCardContribution[] = [];

/** Asks the shell to read the workspace's navigation, and so its apps' cards, again. */
const readCardsAgain = () => window.dispatchEvent(new Event(FEATURES_CHANGED_EVENT));
/** The workspace's default theme changed: the contributions carry it, so read them again. */
const readThemesAgain = readCardsAgain;

/** The workspace home: an app's Today, or the features the workspace has enabled, each opening its own destination. */
function WorkspaceHome({model, app, onNavigate, headingRef, today}: Pick<AppShellProps, 'model' | 'onNavigate'> & {app?: ShellApp; headingRef: React.RefObject<HTMLHeadingElement | null>; today: TodaySources}) {
  const t = useT();
  const text = useAppText();
  const appItems = useAppNavigation(app, model.navigation);
  const workspace = model.workspaces.find(item => item.id === model.activeWorkspaceId);
  const now = new Date();
  // Only a workspace kept on this device removes its own deleted records (ADR 0055 §5).
  const removal = useMemo(() => workspace?.mode === 'local' ? createRemovalClient(workspace.id) : null, [workspace?.id, workspace?.mode]);
  const removalNotice = removal && <RecycleBinRemovalNotice key={workspace?.id} client={removal} onNavigate={onNavigate} onDismissed={() => headingRef.current?.focus()} />;
  // A workspace with nothing in navigation yet (a new local workspace, say)
  // still opens its pages; its home points at where features come from.
  if (model.navigation.length === 0) return <div className="content-canvas">
    <header className="page-header"><div><p className="page-header__breadcrumb">{t('shell.breadcrumb.workspace')}</p><h1 ref={headingRef} tabIndex={-1}>{workspace?.name ?? t('shell.breadcrumb.workspace')}</h1></div></header>
    {removalNotice}
    {model.permissions.includes('objects.manage')
      ? <EmptyState title={t('shell.home.no_features.title')} description={t('shell.home.no_features.create_object')} action={<Button size="small" variant="secondary" onClick={() => onNavigate(objectManagerRoute)}>{t('shell.home.no_features.open_object_manager')}</Button>} />
      : <EmptyState title={t('shell.home.no_features.title')} description={model.message ? t(shellMessageIds[model.message]) : t('shell.home.no_features.ask_admin')} />}
  </div>;
  const firstName = model.user.displayName.split(' ')[0] ?? '';
  // An app's home is its Today (ADR 0041 §5, §6): its name in the breadcrumb,
  // its cards as the host offers them, then its items.
  if (app) return <div className="content-canvas workspace-home">
    <header className="page-header">
      <div>
        <p className="page-header__breadcrumb">{text.label(app)}</p>
        <h1 ref={headingRef} tabIndex={-1}>{t.rich('shell.home.greeting', {part: partOfDay(now), name: quote(firstName)})}</h1>
        <p>{t.intl.formatDate(now, {weekday: 'long', day: 'numeric', month: 'long'})}</p>
      </div>
    </header>
    <ConflictsNotice onNavigate={onNavigate} />
    {removalNotice}
    {((app.cards && app.cards.length > 0) || today.manage || today.widgets) && <TodayCards cards={app.cards ?? noCards} client={today.cards} describe={today.describe} userName={today.userName} onNavigate={onNavigate} layoutScope={{workspaceId: model.activeWorkspaceId, memberId: model.user.id, appId: app.id}} manage={today.manage && {...today.manage, appId: app.id}} widgets={today.widgets && {...today.widgets, appId: app.id}} />}
    <section className={app.cards && app.cards.length > 0 ? 'home-apps today-items' : 'home-apps'} aria-labelledby="home-apps-heading">
      <h2 id="home-apps-heading">{t.rich('shell.apps.home_items', {app: quote(text.label(app))})}</h2>
      <ul>
        {appItems.map((item, index) => <li key={item.id}>
          <a href={item.route} className="home-app" onClick={event => { event.preventDefault(); onNavigate(item.route); }}>
            <ObjectTile item={item} size="large" />
            <span className="home-app__text"><strong>{item.label}</strong><span>{t('shell.apps.item_kind', {kind: appItemKind(app.items[index])})}</span></span>
            <ArrowRight aria-hidden="true" />
          </a>
        </li>)}
      </ul>
    </section>
  </div>;
  return <div className="content-canvas workspace-home">
    <header className="page-header">
      <div>
        <p className="page-header__breadcrumb">{t.intl.formatDate(now, {weekday: 'long', day: 'numeric', month: 'long'})}</p>
        <h1 ref={headingRef} tabIndex={-1}>{t.rich('shell.home.greeting', {part: partOfDay(now), name: quote(firstName)})}</h1>
        <p>{workspace ? t.rich('shell.home.features_enabled', {count: model.navigation.length, workspace: quote(workspace.name)}) : t('shell.home.features_enabled_here', {count: model.navigation.length})}</p>
      </div>
    </header>
    <ConflictsNotice onNavigate={onNavigate} />
    {removalNotice}
    <section className="home-apps" aria-labelledby="home-apps-heading">
      <h2 id="home-apps-heading">{t('shell.home.your_features')}</h2>
      <ul>
        {model.navigation.map(item => <li key={item.id}>
          <a href={item.route} className="home-app" onClick={event => { event.preventDefault(); onNavigate(item.route); }}>
            <ObjectTile item={item} size="large" />
            <span className="home-app__text"><strong>{item.label}</strong><span>{t.rich('shell.home.open_feature', {feature: quote(item.label)})}</span></span>
            <ArrowRight aria-hidden="true" />
          </a>
        </li>)}
      </ul>
    </section>
  </div>;
}

function WorkspaceControl({model, onWorkspaceChange, compact = false}: Pick<AppShellProps, 'model' | 'onWorkspaceChange'> & {compact?: boolean}) {
  const workspace = model.workspaces.find(item => item.id === model.activeWorkspaceId);
  const t = useT();
  return <label className={compact ? 'workspace-control workspace-control--compact' : 'workspace-control'}>
    <span className="sr-only">{t('shell.workspace.active')}</span>
    {!compact && <span className="workspace-control__icon"><Buildings aria-hidden="true" weight="fill" /></span>}
    <select value={model.activeWorkspaceId} onChange={event => onWorkspaceChange(event.target.value)} disabled={model.status === 'loading' || model.workspaces.length === 0}>
      {model.workspaces.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
    </select>
    <CaretDown aria-hidden="true" />
  </label>;
}

function UserMenu({model, onNavigate, onSignOut}: Pick<AppShellProps, 'model' | 'onNavigate' | 'onSignOut'>) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [signingOut, setSigningOut] = useState(false);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const [opened, setOpened] = useState(0);
  // Counted afresh each time the menu opens.
  const drafts = useDraftList(opened);
  const hasDrafts = React.useContext(DraftsContext) !== null;
  useEffect(() => {
    if (!open) return;
    const close = (event: KeyboardEvent) => {
      if (event.key === 'Escape') { setOpen(false); buttonRef.current?.focus(); }
    };
    document.addEventListener('keydown', close);
    return () => document.removeEventListener('keydown', close);
  }, [open]);

  return <div className="user-menu">
    <button ref={buttonRef} className="user-menu__trigger" aria-expanded={open} aria-haspopup="menu" onClick={() => { if (!open) setOpened(value => value + 1); setOpen(value => !value); }}>
      <Avatar name={model.user.displayName} size="small" />
      <span className="user-menu__identity"><strong>{model.user.displayName}</strong></span>
      <CaretDown aria-hidden="true" />
    </button>
    {open && <div className="user-menu__popover" aria-label={t('shell.user_menu.label')}>
      <div className="user-menu__summary"><Avatar name={model.user.displayName} /><div><strong>{model.user.displayName}</strong></div></div>
      <button onClick={() => { setOpen(false); onNavigate(`/users/${encodeURIComponent(model.user.id)}`); }}><UserCircle aria-hidden="true" />{t('shell.user_menu.details')}</button>
      {hasDrafts && <button onClick={() => { setOpen(false); onNavigate(draftsRoute); }}><Note aria-hidden="true" />{t('shell.user_menu.drafts', {count: drafts.drafts.length})}</button>}
      <button disabled={!onSignOut || signingOut} aria-busy={signingOut || undefined} onClick={() => { if (!onSignOut) return; setSigningOut(true); onSignOut(); }}><SignOut aria-hidden="true" />{signingOut ? t('shell.user_menu.signing_out') : t('shell.user_menu.sign_out')}</button>
    </div>}
  </div>;
}

function ShellState({model, onRetry}: Pick<AppShellProps, 'model' | 'onRetry'>) {
  const t = useT();
  const message = model.message ? t(shellMessageIds[model.message]) : undefined;
  if (model.status === 'loading') return <section className="shell-state" aria-label={t('shell.state.loading_features')}><Skeleton label={t('shell.state.loading_features')} lines={3} /><Skeleton label={t('shell.state.loading_navigation')} lines={2} /></section>;
  if (model.status === 'empty') return <EmptyState title={t('shell.home.no_features.title')} description={message ?? t('shell.state.empty')} />;
  if (model.status === 'denied') return <div className="shell-state"><Alert variant="warning" title={t('shell.state.denied_title')}>{message}</Alert><p>{t('shell.state.denied_help')}</p></div>;
  if (model.status === 'error') return <div className="shell-state"><Alert variant="danger" title={t('shell.state.error_title')}>{message}</Alert><Button variant="secondary" onClick={onRetry}>{t('common.try_again')}</Button></div>;
  return null;
}

function SettingsLink({route, title, description, onNavigate}: {route: string; title: string; description: string; onNavigate: (route: string) => void}) {
  return <li><a href={route} onClick={event => { event.preventDefault(); onNavigate(route); }}><strong>{title}</strong><span>{description}</span></a></li>;
}

function SettingsHome({onNavigate, headingRef, canManageObjects, canReadDeviceEnergy, tabs, opening}: Pick<AppShellProps, 'onNavigate'> & {headingRef: React.RefObject<HTMLHeadingElement | null>; canManageObjects: boolean; canReadDeviceEnergy: boolean; tabs?: TabBarState; opening?: OpeningApp}) {
  const t = useT();
  // A choice is kept on the device in its app, and in the browser on the web.
  const inShell = inDeviceShell();
  // One member and no server: no reporting lines, and no devices signed in to it.
  const onlyHere = useOnlyHere();
  const appText = useAppText();
  // The member's own battery use, where the device shell keeps reports.
  const ownBattery = useDeviceMenu()?.battery !== undefined;
  // The arrival prompt, where the phone has it and the workspace asks.
  const arrival = useArrivalState();
  const ownArrival = arrival?.available === true && (arrival.offered || arrival.enabled);
  // What the lock screen shows, where the phone has it and the workspace declares something.
  const activity = useActivityState();
  const ownActivity = activity?.available === true && activity.activities.length > 0;
  // Which maps app gives directions, where the phone has more than one; and the yes to routes, to take it back.
  const apps = useNavigationApps();
  const [ways] = useWays();
  const ownNavigation = (apps?.length ?? 0) > 1 || ways?.allowed === true;
  // The reminders, where the phone writes them and the workspace declares one.
  const reminders = useReminderState();
  const ownReminders = reminders?.available === true && reminders.reminders.length > 0;
  return <div className="content-canvas">
    <header className="page-header"><div><p className="page-header__breadcrumb">{t('shell.breadcrumb.workspace')}</p><h1 ref={headingRef} tabIndex={-1}>{t('settings.title')}</h1></div></header>
    <ul className="settings-links">
      <SettingsLink route={objectManagerRoute} title={t('settings.object_manager.title')} description={t('settings.object_manager.description')} onNavigate={onNavigate} />
      {!onlyHere && <SettingsLink route={membersRoute} title={t('settings.members.title')} description={t('settings.members.description')} onNavigate={onNavigate} />}
      {!onlyHere && <SettingsLink route={devicesRoute} title={t('settings.devices.title')} description={t('settings.devices.description')} onNavigate={onNavigate} />}
      {canReadDeviceEnergy && <SettingsLink route={deviceEnergyRoute} title={t('settings.device_energy.title')} description={t('settings.device_energy.description')} onNavigate={onNavigate} />}
      <SettingsLink route={queryRoute} title={t('settings.query.title')} description={t('settings.query.description')} onNavigate={onNavigate} />
      {canManageObjects && <SettingsLink route={draftSettingsRoute} title={t('settings.record_drafts.title')} description={t('settings.record_drafts.description')} onNavigate={onNavigate} />}
      {canManageObjects && <SettingsLink route={timeZoneSettingsRoute} title={t('settings.time_zone.title')} description={t('settings.time_zone.description')} onNavigate={onNavigate} />}
      <SettingsLink route={addressLookupSettingsRoute} title={t('settings.address_lookup.title')} description={t('settings.address_lookup.description')} onNavigate={onNavigate} />
      <SettingsLink route={addToContactsSettingsRoute} title={t('settings.add_to_contacts.title')} description={t('settings.add_to_contacts.description')} onNavigate={onNavigate} />
      <SettingsLink route={languageSettingsRoute} title={t('settings.language.title')} description={t(inShell ? 'settings.language.description' : 'settings.language.description_browser')} onNavigate={onNavigate} />
      <SettingsLink route={appearanceSettingsRoute} title={t('settings.appearance.title')} description={t(inShell ? 'settings.appearance.description' : 'settings.appearance.description_browser')} onNavigate={onNavigate} />
      {opening && <SettingsLink route={openingAppSettingsRoute} title={t('settings.opening_app.title')} description={t('settings.opening_app.description', {app: appText.label(opening.opens)})} onNavigate={onNavigate} />}
      {tabs && <EditTabsSetting tabs={tabs} />}
      {ownNavigation && <SettingsLink route={navigationSettingsRoute} title={t('settings.navigation.title')} description={t('settings.navigation.description')} onNavigate={onNavigate} />}
      {ownArrival && <SettingsLink route={arrivalSettingsRoute} title={t('settings.arrival.title')} description={t('settings.arrival.description')} onNavigate={onNavigate} />}
      {ownActivity && <SettingsLink route={activitySettingsRoute} title={t('settings.lock_screen.title')} description={t('settings.lock_screen.description')} onNavigate={onNavigate} />}
      {ownReminders && <SettingsLink route={reminderSettingsRoute} title={t('settings.reminders.title')} description={t('settings.reminders.description')} onNavigate={onNavigate} />}
      {ownBattery && <SettingsLink route={batterySettingsRoute} title={t('settings.battery.title')} description={t('settings.battery.description')} onNavigate={onNavigate} />}
      <SettingsLink route={aboutRoute} title={t('settings.about.title')} description={t('settings.about.description')} onNavigate={onNavigate} />
    </ul>
  </div>;
}

function PageContent({route, search = '', model, homeApp, onNavigate, contactsClient, usersClient, devicesClient, deviceEnergyClient, objectsClient, dashboardCardsClient, workspaceCardsClient, personalWidgetsClient, tabs, opening, stay}: Pick<AppShellProps, 'route' | 'search' | 'model' | 'onNavigate' | 'contactsClient' | 'usersClient' | 'devicesClient' | 'deviceEnergyClient' | 'objectsClient' | 'dashboardCardsClient' | 'workspaceCardsClient' | 'personalWidgetsClient'> & {stay: Stay; homeApp?: ShellApp; tabs?: TabBarState; opening?: OpeningApp}) {
  const t = useT();
  const callerPermissions = useMemo(() => new Set(model.permissions), [model.permissions]);
  // The client is recreated only when the workspace or a forced write state
  // changes; other query values must not discard its caches.
  const forcedWriteState = readForcedState(search, 'form-state', writeStates) ?? '';
  const resolvedClient = useMemo(() => contactsClient ?? resolveContactsClient(model.activeWorkspaceId, forcedWriteState ? `?form-state=${forcedWriteState}` : ''), [contactsClient, forcedWriteState, model.activeWorkspaceId]);
  const resolvedUsers = useMemo(() => usersClient ?? resolveUsersClient(model.activeWorkspaceId), [usersClient, model.activeWorkspaceId]);
  const resolvedDevices = useMemo(() => devicesClient ?? resolveDevicesClient(model.activeWorkspaceId), [devicesClient, model.activeWorkspaceId]);
  const resolvedEnergy = useMemo(() => deviceEnergyClient ?? resolveSharedEnergyClient(model.activeWorkspaceId), [deviceEnergyClient, model.activeWorkspaceId]);
  const resolvedObjects = useMemo(() => objectsClient ?? resolveObjectsClient(model.activeWorkspaceId), [objectsClient, model.activeWorkspaceId]);
  const resolvedCards = useMemo(() => dashboardCardsClient ?? resolveDashboardCardsClient(model.activeWorkspaceId), [dashboardCardsClient, model.activeWorkspaceId]);
  // Only the server adds cards for the workspace: a device has no reports
  // to add and refuses the routes, so the device app never offers it.
  const managesCards = callerPermissions.has('reports.manage') && !inDeviceShell();
  const resolvedWorkspaceCards = useMemo(() => workspaceCardsClient ?? createWorkspaceCardsApiClient(model.activeWorkspaceId), [workspaceCardsClient, model.activeWorkspaceId]);
  const resolvedWidgets = useMemo(() => personalWidgetsClient ?? createPersonalWidgetsApiClient(model.activeWorkspaceId), [personalWidgetsClient, model.activeWorkspaceId]);
  const today = useMemo<TodaySources>(() => ({
    cards: resolvedCards,
    describe: (apiName, signal) => resolvedObjects.describe(apiName, signal),
    userName: async id => (await resolvedUsers.getUser(id)).name,
    widgets: {client: resolvedWidgets, objects: async signal => (await resolvedObjects.listObjects(signal)).objects, onChanged: readCardsAgain},
    ...(managesCards ? {manage: {client: resolvedWorkspaceCards, reports: async signal => (await resolvedObjects.listReports(signal)).reports, onChanged: readCardsAgain}} : {}),
  }), [resolvedCards, resolvedObjects, resolvedUsers, managesCards, resolvedWorkspaceCards, resolvedWidgets]);
  const forcedPeopleState = readForcedState(search, 'people-state', peopleStates);
  const forcedDetailState = readForcedState(search, 'detail-state', detailStates);
  const activeContribution = activeContributionFor(model.navigation, route);
  // Contacts routes are still matched here until pages register their own
  // routes; any Contacts-owned app being active unlocks them.
  const contactsActive = activeContribution !== undefined && activeContribution.id.startsWith('contacts');
  const isHome = route === '/';
  // User records belong to the kernel, so any member can open them whatever
  // features are enabled (ADR 0014).
  const userId = route.match(/^\/users\/([^/]+)$/)?.[1];
  // Engine objects and the Object Manager are kernel pages: the engine
  // decides access, and every object answers 404 to callers who cannot read
  // it, whether or not it is in navigation (ADR 0015).
  const objectMatch = route.match(/^\/o\/([^/]+)(?:\/([^/]+))?$/);
  const objectApiName = objectMatch ? decodeRouteSegment(objectMatch[1] ?? '') : undefined;
  const objectRecordId = objectMatch?.[2] ? decodeRouteSegment(objectMatch[2]) : undefined;
  const managedObject = route.match(/^\/settings\/objects\/([^/]+)$/)?.[1];
  const editPersonId = route.match(/^\/contacts\/people\/([^/]+)\/edit$/)?.[1];
  const detailPersonId = route.match(/^\/contacts\/people\/([^/]+)$/)?.[1];
  const editOrganisationId = route.match(/^\/contacts\/organisations\/([^/]+)\/edit$/)?.[1];
  const detailOrganisationId = route.match(/^\/contacts\/organisations\/([^/]+)$/)?.[1];
  const editPersonName = editPersonId ? editPersonId.split('-').map(part => `${part[0]?.toUpperCase() ?? ''}${part.slice(1)}`).join(' ') : '';
  const detailPersonName = detailPersonId ? detailPersonId.split('-').map(part => `${part[0]?.toUpperCase() ?? ''}${part.slice(1)}`).join(' ') : '';
  const organisationName = (editOrganisationId ?? detailOrganisationId)?.split('-').map(part => `${part[0]?.toUpperCase() ?? ''}${part.slice(1)}`).join(' ') ?? '';
  const draftId = new URLSearchParams(search).get('draft') ?? undefined;
  const workspaceMode = model.workspaces.find(item => item.id === model.activeWorkspaceId)?.mode;
  const ownPages = useMemo(() => featuresWithOwnBin(model.navigation), [model.navigation]);
  const iconOf = (object: string) => model.navigation.find(item => item.route === `/o/${object}` || item.route === `/o/${encodeURIComponent(object)}`)?.icon ?? 'cube';
  const title = isHome ? t('shell.title.overview') : userId ? t('shell.title.user') : route === draftsRoute ? t('shell.title.drafts') : route === conflictsRoute ? t('shell.title.conflicts') : route === draftSettingsRoute ? t('settings.record_drafts.title') : route === timeZoneSettingsRoute ? t('settings.time_zone.title') : route === addressLookupSettingsRoute ? t('settings.address_lookup.title') : route === addToContactsSettingsRoute ? t('settings.add_to_contacts.title') : route === recycleBinRoute() ? t('recycle_bin.open') : route === '/settings' ? t('settings.title') : route === languageSettingsRoute ? t('settings.language.title') : route === openingAppSettingsRoute ? t('settings.opening_app.title') : route === aboutRoute ? t('settings.about.title') : route === appearanceSettingsRoute ? t('settings.appearance.title') : route === batterySettingsRoute ? t('settings.battery.title') : route === navigationSettingsRoute ? t('settings.navigation.title') : route === arrivalSettingsRoute ? t('settings.arrival.title') : route === activitySettingsRoute ? t('settings.lock_screen.title') : route === reminderSettingsRoute ? t('settings.reminders.title') : route === objectManagerRoute || managedObject ? t('settings.object_manager.title') : route === membersRoute ? t('settings.members.title') : route === devicesRoute ? t('settings.devices.title') : route === deviceEnergyRoute ? t('settings.device_energy.title') : route === queryRoute ? t('settings.query.title') : route === reportsRoute || route.startsWith(`${reportsRoute}/`) ? t('shell.title.reports') : route === searchRoute ? t('search.title') : objectApiName ? (activeContribution?.label ?? t('shell.title.records')) : route === '/contacts/people/new' ? t('shell.title.add_person') : route === '/contacts/organisations/new' ? t('shell.title.add_organisation') : editPersonId ? t('shell.title.edit', {name: editPersonName}) : detailPersonId ? detailPersonName : editOrganisationId ? t('shell.title.edit', {name: organisationName}) : detailOrganisationId ? organisationName : route === '/contacts/organisations' ? t('shell.title.organisations') : activeContribution?.label ?? t('shell.title.unavailable');
  const subtitle = activeContribution ? t.rich('shell.page.manage_feature', {feature: quote(activeContribution.label)}) : t('shell.page.route_unavailable_here');
  const headingRef = useRef<HTMLHeadingElement>(null);
  const hasMounted = useRef(false);

  useEffect(() => {
    document.title = t('shell.document_title', {page: title});
    if (hasMounted.current) headingRef.current?.focus({preventScroll: true});
    hasMounted.current = true;
  }, [title, model.activeWorkspaceId, t]);

  if (route === '/settings') return <SettingsHome onNavigate={onNavigate} headingRef={headingRef} canManageObjects={callerPermissions.has('objects.manage')} canReadDeviceEnergy={callerPermissions.has(energyReadPermission)} tabs={tabs} opening={opening} />;
  if (route === languageSettingsRoute) return <LanguageSettingsPage onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === openingAppSettingsRoute) return <OpeningAppSettingsPage opening={opening} onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === batterySettingsRoute) return <BatterySettingsPage onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === navigationSettingsRoute) return <NavigationSettingsPage onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === arrivalSettingsRoute) return <ArrivalSettingsPage onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === activitySettingsRoute) return <ActivitySettingsPage onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === reminderSettingsRoute) return <ReminderSettingsPage onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === aboutRoute) return <AboutPage onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === appearanceSettingsRoute) return <AppearanceSettingsPage onNavigate={onNavigate} headingRef={headingRef} workspaceDefault={callerPermissions.has('workspace.settings.manage') ? {workspaceId: model.activeWorkspaceId, onChanged: readThemesAgain} : undefined} />;
  if (route === draftsRoute) return <DraftsPage client={resolvedObjects} onNavigate={onNavigate} headingRef={headingRef} focusDraft={draftId} />;
  if (route === conflictsRoute) return <ConflictsPage client={resolvedObjects} onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === draftSettingsRoute) return <DraftSettingsPage workspaceId={model.activeWorkspaceId} canManage={callerPermissions.has('objects.manage')} headingRef={headingRef} />;
  if (route === timeZoneSettingsRoute) return <TimeZoneSettingsPage workspaceId={model.activeWorkspaceId} canManage={callerPermissions.has('objects.manage')} headingRef={headingRef} />;
  if (route === addressLookupSettingsRoute) return <AddressLookupSettingsPage workspaceId={model.activeWorkspaceId} canManage={callerPermissions.has(mapsSettingsManagePermission)} headingRef={headingRef} onNavigate={onNavigate} />;
  if (route === addToContactsSettingsRoute) return <AddToContactsSettingsPage workspaceId={model.activeWorkspaceId} canManage={callerPermissions.has(contactsExportManagePermission)} headingRef={headingRef} onNavigate={onNavigate} />;
  if (route === recycleBinRoute()) return <RecycleBinPage client={resolvedObjects} memberId={model.user.id} type={new URLSearchParams(search).get('type') || undefined} onDevice={workspaceMode === 'replica'} deviceOnly={workspaceMode === 'local'} canRemove={callerPermissions.has('records.modify_all')} stay={stay} iconOf={iconOf} ownPages={ownPages} onNavigate={onNavigate} headingRef={headingRef} />;
  if (workspaceMode === 'local' && (route === membersRoute || route === devicesRoute)) return <NotUsedHere title={title} onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === membersRoute) return <MembersPage client={resolvedObjects} onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === deviceEnergyRoute) return <DeviceEnergyPage client={resolvedEnergy} canRead={callerPermissions.has(energyReadPermission)} onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === devicesRoute) return <DevicesPage client={resolvedDevices} address={currentWorkspaceAddress(model.activeWorkspaceId)} onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === queryRoute) return <QueryConsole client={resolvedObjects} onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === reportsRoute || route.startsWith(`${reportsRoute}/`)) return <ReportsPage client={resolvedObjects} route={route} onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === searchRoute) return <SearchResultsPage client={resolvedObjects} search={search} onNavigate={onNavigate} headingRef={headingRef} />;
  if (route === objectManagerRoute) return <ObjectManager client={resolvedObjects} onNavigate={onNavigate} headingRef={headingRef} />;
  if (managedObject) return <ObjectManagerDetail key={managedObject} client={resolvedObjects} apiName={decodeRouteSegment(managedObject)} onNavigate={onNavigate} headingRef={headingRef} />;
  if (objectApiName && objectRecordId === 'new') return <NewRecordPage key={`${objectApiName}/${draftId ?? ''}`} client={resolvedObjects} apiName={objectApiName} onNavigate={onNavigate} headingRef={headingRef} draftId={draftId} />;
  if (objectApiName && objectRecordId) return <ObjectRecordPage key={`${objectApiName}/${objectRecordId}/${draftId ?? ''}`} client={resolvedObjects} apiName={objectApiName} recordId={objectRecordId} onNavigate={onNavigate} headingRef={headingRef} draftId={draftId} memberName={model.user.displayName} synced={workspaceMode === 'replica'} />;
  if (objectApiName) return <ObjectHome key={objectApiName} client={resolvedObjects} apiName={objectApiName} onNavigate={onNavigate} headingRef={headingRef} preferenceScope={{workspaceId: model.activeWorkspaceId, memberId: model.user.id}} requestedView={requestedView(search)} />;
  if (userId) return <UserRecordPage key={userId} userId={decodeRouteSegment(userId)} client={resolvedUsers} headingRef={headingRef} onNavigate={onNavigate} onTitle={name => { document.title = t('shell.document_title', {page: name}); }} />;
  if (route === '/contacts/people/new' && contactsActive) return <PersonForm client={resolvedClient} onNavigate={onNavigate} permissions={callerPermissions} />;
  if (editPersonId && contactsActive) return <PersonForm key={editPersonId} client={resolvedClient} personId={editPersonId} onNavigate={onNavigate} permissions={callerPermissions} />;
  if (detailPersonId && contactsActive) return <PersonDetail key={detailPersonId} client={resolvedClient} personId={detailPersonId} workspaceId={model.activeWorkspaceId} onNavigate={onNavigate} permissions={callerPermissions} forcedState={forcedDetailState} />;
  if ((route === '/contacts/organisations/new' || editOrganisationId) && contactsActive) {
    if (!callerPermissions.has('contacts.organisations.write')) return <div className="content-canvas"><Alert variant="warning" title={t('shell.page.route_unavailable')}>{t('shell.organisations.no_write')}</Alert></div>;
    return <div className="content-canvas"><header className="page-header"><div><p className="page-header__breadcrumb">{t('shell.organisations.breadcrumb')}</p><h1 tabIndex={-1}>{title}</h1></div></header><Alert variant="info" title={t('shell.organisations.form_ready_title')}>{t('shell.organisations.form_ready')}</Alert><Button variant="secondary" onClick={() => onNavigate('/contacts/organisations')}>{t('shell.organisations.back')}</Button></div>;
  }
  if (detailOrganisationId && contactsActive) return <OrganisationDetail key={detailOrganisationId} organisationId={detailOrganisationId} workspaceId={model.activeWorkspaceId} onNavigate={onNavigate} callerPermissions={callerPermissions} />;
  if (route === '/contacts/organisations' && contactsActive) return <OrganisationDirectory search={search} onNavigate={onNavigate} callerPermissions={callerPermissions} />;
  if (route === '/contacts' && contactsActive) return <PeopleDirectory route={route} search={search} client={resolvedClient} onNavigate={onNavigate} permissions={callerPermissions} forcedState={forcedPeopleState} />;

  if (isHome) return <WorkspaceHome model={model} app={homeApp} onNavigate={onNavigate} headingRef={headingRef} today={today} />;
  if (!activeContribution) return <div className="content-canvas"><header className="page-header"><div><p className="page-header__breadcrumb">{t('shell.breadcrumb.workspace')}</p><h1 ref={headingRef} tabIndex={-1}>{title}</h1><p>{subtitle}</p></div></header><Alert variant="warning" title={t('shell.page.route_unavailable')}>{t('shell.page.feature_unavailable')}</Alert></div>;

  return <div className="content-canvas">
    <header className="page-header">
      <div><p className="page-header__breadcrumb">{t.rich('shell.breadcrumb.feature', {feature: quote(activeContribution.label)})}</p><h1 ref={headingRef} tabIndex={-1}>{title}</h1><p>{subtitle}</p></div>
    </header>
    <section className="module-ready" aria-labelledby="module-ready-heading"><div className="module-ready__icon"><ObjectGlyph icon={activeContribution.icon} /></div><div><p className="app-eyebrow">{t('shell.feature.enabled')}</p><h2 id="module-ready-heading">{t.rich('shell.feature.ready', {feature: quote(activeContribution.label)})}</h2><p>{t('shell.feature.ready_detail')}</p></div></section>
  </div>;
}

/** A page about a workspace's other members or its server, opened by a link in one kept only on this device. */
function NotUsedHere({title, onNavigate, headingRef}: {title: string; onNavigate: (route: string) => void; headingRef: React.RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  return <div className="content-canvas"><header className="page-header"><div>
    <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
    <h1 ref={headingRef} tabIndex={-1}>{title}</h1>
    <p>{t('shell.page.not_used_only_here')}</p>
  </div></header></div>;
}

/** The view an address asks an object's home for, as an app item opens it (`?view=board`). */
function requestedView(search: string): 'table' | 'board' | 'calendar' | undefined {
  const view = new URLSearchParams(search).get('view');
  return view === 'board' || view === 'calendar' ? view : view === 'list' ? 'table' : undefined;
}

function decodeRouteSegment(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

/**
 * Keeps focus inside an open modal panel: focus moves into it as it opens,
 * Tab cycles within it, and Escape closes it unless it is held open.
 */
function useModalFocus(open: boolean, ref: React.RefObject<HTMLDivElement | null>, held: boolean, onClose: () => void) {
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const heldRef = useRef(held);
  heldRef.current = held;
  useEffect(() => {
    if (!open) return;
    ref.current?.querySelector<HTMLElement>('a, button:not(:disabled), select, input')?.focus();
    const keys = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !heldRef.current) closeRef.current();
      if (event.key === 'Tab' && ref.current) {
        const focusable = Array.from(ref.current.querySelectorAll<HTMLElement>('a[href], button:not(:disabled), select:not(:disabled), input:not(:disabled), textarea:not(:disabled)'));
        const first = focusable[0];
        const last = focusable[focusable.length - 1];
        if (!first || !last) return;
        if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); }
        else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
      }
    };
    document.addEventListener('keydown', keys);
    return () => document.removeEventListener('keydown', keys);
  }, [open, ref]);
}

export function AppShell({model, route, search, announcement, onNavigate, onWorkspaceChange, onRetry, contactsClient, usersClient, devicesClient, deviceEnergyClient, objectsClient, dashboardCardsClient, workspaceCardsClient, personalWidgetsClient, conflictsClient, onSignOut, draftRuntime}: AppShellProps) {
  const t = useT();
  // A workspace with no navigation yet still opens its pages, and their
  // forms keep drafts as in a ready one.
  const pagesOpen = model.status === 'ready' || (model.status === 'empty' && model.activeWorkspaceId !== '');
  const built = useDraftRuntime(draftRuntime === undefined ? model.drafts : null, model.user.id, model.activeWorkspaceId, pagesOpen);
  const drafts = draftRuntime === undefined ? built : draftRuntime;
  const [drawerOpen, setDrawerOpen] = useState(false);
  // The open workspace's controls, in the device shell (DeviceMenu.tsx).
  const deviceMenu = useDeviceMenu();
  const [workspaceSheetOpen, setWorkspaceSheetOpen] = useState(false);
  // While a recovery key is shown in the menu, nothing may close it.
  const holdOpen = deviceMenu?.holdOpen ?? false;
  const attentionId = useId();
  const workspaceSheetRef = useRef<HTMLDivElement>(null);
  const workspaceButtonRef = useRef<HTMLButtonElement>(null);
  const shellFormFactor = useResponsiveFormFactor();
  // Sync conflicts wait for review only where the host holds them (ADR 0036 slice 2).
  const offersConflicts = model.syncConflicts === true && model.status === 'ready' && model.activeWorkspaceId !== '';
  const resolvedConflicts = useMemo(() => offersConflicts ? conflictsClient ?? createConflictsApiClient(model.activeWorkspaceId) : null, [offersConflicts, conflictsClient, model.activeWorkspaceId]);
  const drawerRef = useRef<HTMLDivElement>(null);
  const mainRef = useRef<HTMLElement>(null);
  const menuButtonRef = useRef<HTMLButtonElement>(null);
  const focusedWorkspaceRef = useRef(model.activeWorkspaceId);
  const activeWorkspace = model.workspaces.find(item => item.id === model.activeWorkspaceId);
  // A link saved before the workspace moved to the engine opens the same
  // record on the generic pages (ADR 0035 §3), without a history entry to
  // bounce back through.
  // An object's own recycle bin is the workspace's now, with its type chosen (ADR 0056 §1).
  const moved = movedBinRoute(route, search) ?? (model.status === 'ready' ? movedRoute(model.navigation, route) : undefined);
  useEffect(() => {
    if (moved && pagesOpen) onNavigate(moved, {replace: true});
  }, [moved, pagesOpen, onNavigate]);

  const closeDrawer = () => {
    if (holdOpen) return;
    setDrawerOpen(false);
    menuButtonRef.current?.focus();
  };
  const closeWorkspaceSheet = () => {
    if (holdOpen) return;
    setWorkspaceSheetOpen(false);
    workspaceButtonRef.current?.focus();
  };
  useModalFocus(drawerOpen, drawerRef, holdOpen, closeDrawer);
  useModalFocus(workspaceSheetOpen, workspaceSheetRef, holdOpen, closeWorkspaceSheet);

  useEffect(() => {
    if (holdOpen) return;
    if (shellFormFactor === 'wide') setDrawerOpen(false);
    else setWorkspaceSheetOpen(false);
  }, [shellFormFactor, holdOpen]);
  // Outside a workspace's device shell there is no sheet to show.
  useEffect(() => {
    if (!deviceMenu) setWorkspaceSheetOpen(false);
  }, [deviceMenu]);

  useEffect(() => {
    if (model.status !== 'ready' || focusedWorkspaceRef.current === model.activeWorkspaceId) return;
    focusedWorkspaceRef.current = model.activeWorkspaceId;
    mainRef.current?.querySelector<HTMLHeadingElement>('h1')?.focus({preventScroll: true});
  }, [model.activeWorkspaceId, model.status]);

  // Apps (ADR 0041 §6): which one is current, which opens on start, and the
  // switches a deep link makes for this visit. Only the host's apps are
  // offered; choices are kept on this device, per workspace and member.
  const apps = useMemo(() => shellApps(model.apps, model.navigation), [model.apps, model.navigation]);
  const guidedCreates = useMemo(() => model.guidedCreates ?? [], [model.guidedCreates]);
  const themes = useMemo(() => model.themes ?? themesFromApi(undefined), [model.themes]);
  const appearanceScope = useMemo(() => ({workspaceId: model.activeWorkspaceId, userId: model.user.id}), [model.activeWorkspaceId, model.user.id]);
  // The workspace keeps a copy of the choice (ADR 0047 §8): in a browser,
  // and on a device in a synced workspace, whose bridge answers from the
  // replica. A local workspace keeps the choice on the device only.
  const workspaceMode = model.workspaces.find(workspace => workspace.id === model.activeWorkspaceId)?.mode;
  const appearanceClient = useMemo(() => workspaceKeepsAppearance(inDeviceShell(), workspaceMode) ? createAppearanceClient(model.activeWorkspaceId) : null, [model.activeWorkspaceId, workspaceMode]);
  // Address lookup on the place step is the device shell's: a browser has no maps to ask (ADR 0046 §4).
  // Only a local workspace is changed here: a synced device leaves its settings to the server.
  const turnsOnLookup = workspaceMode === 'local' && (model.permissions ?? []).includes(mapsSettingsManagePermission);
  const addressLookup = useMemo(() => {
    if (!inDeviceShell() || model.status !== 'ready') return null;
    const settings = createWorkspaceSettingsClient(model.activeWorkspaceId);
    // Saved addresses are looked up only while lookup itself is not off.
    const turnOn = async () => {
      const now = await settings.get();
      await settings.setAddressLookup({...(now.addressLookup.ios === false ? {ios: true} : {}), saved_ios: true}, now.version);
    };
    return {client: createAddressLookupClient(), ...(turnsOnLookup ? {turnOn} : {})};
  }, [model.status, model.activeWorkspaceId, turnsOnLookup]);
  const memberId = model.user.id;
  const workspaceId = model.activeWorkspaceId;
  const [choices, setChoices] = useState<AppChoices>({});
  useEffect(() => {
    const scope = {workspaceId, memberId};
    setChoices({device: readAppChoice('device', scope), member: readAppChoice('default', scope)});
  }, [workspaceId, memberId]);
  const [visit, setVisit] = useState<{workspace: string; app: string} | undefined>();
  const [appAnnouncement, setAppAnnouncement] = useState('');
  const visitApp = visit?.workspace === workspaceId ? apps.find(app => app.id === visit.app) : undefined;
  const chosenApp = visitApp ?? defaultApp(apps, choices);
  const currentApp = appForRoute(apps, chosenApp, route);
  const offersApps = model.status === 'ready' && (apps.length > 1 || apps[0]?.allFeatures !== true);
  const appText = useAppText();
  useEffect(() => {
    // A deep link to an object the chosen app lacks opens in the first app that has it, for this visit only.
    if (!currentApp || !chosenApp || currentApp.id === chosenApp.id) return;
    setVisit({workspace: workspaceId, app: currentApp.id});
    setAppAnnouncement(t('shell.apps.switched', {app: appText.label(currentApp)}));
  }, [currentApp, chosenApp, workspaceId, t, appText]);
  const chooseApp = (app: ShellApp) => {
    setVisit({workspace: workspaceId, app: app.id});
    setAppAnnouncement(t('shell.apps.switched', {app: appText.label(app)}));
    navigate('/');
  };
  const makeDefault = (app: ShellApp, kind: 'member' | 'device') => {
    const kept = writeAppChoice(kind === 'member' ? 'default' : 'device', {workspaceId, memberId}, app.id);
    if (!kept) { setAppAnnouncement(t('shell.apps.not_saved')); return; }
    setChoices(previous => (kind === 'member' ? {...previous, member: app.id} : {...previous, device: app.id}));
    setAppAnnouncement(t(kind === 'member' ? 'shell.apps.default_saved' : 'shell.apps.device_saved', {app: appText.label(app)}));
  };
  const switcherProps = currentApp ? {apps, current: currentApp, memberDefault: memberDefaultApp(apps, choices)?.id, deviceChoice: choices.device, onChoose: chooseApp, onMakeDefault: makeDefault} : undefined;
  // The same choice in Settings, where there is one to make. What is on
  // screen stays: it is for the next time.
  const opens = defaultApp(apps, choices);
  const opening: OpeningApp | undefined = apps.length > 1 && opens ? {apps, opens, onChoose: app => {
    if (!writeOpeningApp({workspaceId, memberId}, app.id)) return false;
    if (currentApp) setVisit({workspace: workspaceId, app: currentApp.id});
    setChoices({member: app.id});
    return true;
  }} : undefined;
  // The home of a workspace without apps stays as it was.
  const homeApp = offersApps ? currentApp : undefined;
  // Only a workspace kept on this device holds photos and signatures (ADR 0055 §11).
  const files = useMemo(() => captureScreens && activeWorkspace?.mode === 'local' ? createFilesClient(activeWorkspace.id) : null, [activeWorkspace?.id, activeWorkspace?.mode]);
  // The phone's tab bar (compact layout only): the current app's areas, or the workspace's navigation.
  const tabItems = useAppNavigation(currentApp, model.navigation);
  const tabs = useTabBar({workspaceId, app: currentApp, items: tabItems, navigation: model.navigation, homeLabel: homeApp ? t('shell.tabs.today') : t('shell.nav.home')});

  const navigate = (nextRoute: string, options?: {replace?: boolean}) => {
    if (holdOpen) return;
    setDrawerOpen(false);
    setWorkspaceSheetOpen(false);
    if (options) onNavigate(nextRoute, options);
    else onNavigate(nextRoute);
  };
  // A tap on what the lock screen shows (ADR 0054 §2) opens the home of the
  // app that lists the record's object: the shell names the object only.
  const openListOf = (object: string) => {
    const app = appListingObject(apps, currentApp, object);
    if (app && app.id !== currentApp?.id) chooseApp(app);
    else navigate('/');
  };
  const shellLabel = useMemo(() => t.accessibleName('shell.application', {workspace: activeWorkspace?.name ?? t('shell.brand')}), [activeWorkspace, t]);
  const searchClient = useMemo(() => objectsClient ?? resolveObjectsClient(model.activeWorkspaceId), [objectsClient, model.activeWorkspaceId]);
  const offersBin = useOffersRecycleBin(model, pagesOpen, searchClient);
  const stay = useStay(workspaceId, memberId, route);

  return <AppearanceProvider scope={appearanceScope} themes={themes} client={appearanceClient}><DraftsContext.Provider value={drafts}><GuidedCreatesContext.Provider value={guidedCreates}><AddressLookupContext.Provider value={addressLookup}><DirectionsProvider><div className="shell" aria-label={shellLabel} data-tab-bar={shellFormFactor === 'compact' && model.status === 'ready' ? 'shown' : undefined}>
    <a className="skip-link" href="#main-content">{t('shell.skip_to_main')}</a>
    <div className="sr-only" aria-live="polite" aria-atomic="true">{announcement}</div>
    <div className="sr-only" aria-live="polite" aria-atomic="true">{appAnnouncement}</div>

    <aside className="shell-rail density-fixed">
      <a className="brand" href="/" aria-label={t('shell.brand_home')} onClick={event => { event.preventDefault(); navigate('/'); }}><img src={brandMark} alt="" /><span>{t('shell.brand')}</span></a>
      <ShellNavigation offersBin={offersBin} model={model} route={route} search={search} app={currentApp} onNavigate={navigate} />
      {deviceMenu && <div className="shell-rail__workspace">
        <button ref={workspaceButtonRef} type="button" className="shell-nav__link" aria-expanded={workspaceSheetOpen} aria-controls="workspace-sheet"
          aria-describedby={deviceMenu.attention ? `${attentionId}-rail` : undefined} onClick={() => setWorkspaceSheetOpen(true)}>
          <span className="shell-nav__icon"><Buildings aria-hidden="true" />{deviceMenu.attention && <span className="attention-dot" aria-hidden="true" />}</span>
          <span className="shell-nav__caption" aria-hidden="true">{t('shell.breadcrumb.workspace')}</span>
          <span className="shell-nav__label">{t('shell.breadcrumb.workspace')}</span>
        </button>
        {deviceMenu.attention && <span id={`${attentionId}-rail`} className="sr-only">{t('device.menu.attention')}</span>}
      </div>}
    </aside>

    <header className="shell-topbar density-fixed">
      <button ref={menuButtonRef} className="mobile-menu-button" aria-label={t('shell.nav.open')} aria-expanded={drawerOpen} aria-controls="mobile-navigation"
        aria-describedby={deviceMenu?.attention ? attentionId : undefined} onClick={() => setDrawerOpen(true)}>
        <List aria-hidden="true" />{deviceMenu?.attention && <span className="attention-dot" aria-hidden="true" />}
      </button>
      {deviceMenu?.attention && <span id={attentionId} className="sr-only">{t('device.menu.attention')}</span>}
      <div className="topbar-context">
        <WorkspaceControl model={model} onWorkspaceChange={onWorkspaceChange} />
        {offersApps && switcherProps && <AppSwitcher {...switcherProps} />}
      </div>
      {model.status === 'ready' ? <GlobalSearch key={model.activeWorkspaceId} client={searchClient} onNavigate={navigate} /> : <label className="global-search"><MagnifyingGlass aria-hidden="true" /><span className="sr-only">{t('search.label')}</span><input type="search" placeholder={t('search.label')} disabled /><kbd>{t('search.shortcut')}</kbd></label>}
      <div className="topbar-actions">{model.status === 'ready' && <GlobalNew key={model.activeWorkspaceId} client={searchClient} onNavigate={navigate} />}<IconButton label={t('shell.help')} variant="quiet" icon={<Question aria-hidden="true" />} /><UserMenu model={model} onNavigate={navigate} onSignOut={onSignOut && (() => { stay.end(); onSignOut(); })} /></div>
    </header>

    {/* Held open, the menu stays on screen at any width: the wide layout
        would hide it, and with it the recovery key that holds it open. */}
    {drawerOpen && <div className={holdOpen ? 'mobile-drawer-layer mobile-drawer-layer--held' : 'mobile-drawer-layer'}>
      <button className="mobile-drawer-backdrop" aria-label={t('shell.nav.close')} disabled={holdOpen} onClick={closeDrawer} />
      <div ref={drawerRef} className="mobile-drawer" id="mobile-navigation" role="dialog" aria-modal="true" aria-label={t('shell.nav.menu')}>
        <div className="mobile-drawer__header"><a className="brand" href="/" onClick={event => { event.preventDefault(); navigate('/'); }}><img src={brandMark} alt="" /><span>{t('shell.brand')}</span></a><IconButton label={t('shell.nav.close')} variant="quiet" icon={<X aria-hidden="true" />} disabled={holdOpen} onClick={closeDrawer} /></div>
        <WorkspaceControl compact model={model} onWorkspaceChange={onWorkspaceChange} />
        {offersApps && switcherProps && <DrawerApps {...switcherProps} onChoose={app => { if (holdOpen) return; setDrawerOpen(false); chooseApp(app); }} />}
        <ShellNavigation mobile offersBin={offersBin} model={model} route={route} search={search} app={currentApp} onNavigate={navigate} />
        <DeviceMenuSection />
        <DeviceMenuExit />
      </div>
    </div>}

    {workspaceSheetOpen && deviceMenu && <div className="workspace-sheet-layer">
      <button className="workspace-sheet-backdrop" aria-label={t('common.close')} disabled={holdOpen} onClick={closeWorkspaceSheet} />
      <div ref={workspaceSheetRef} className="workspace-sheet" id="workspace-sheet" role="dialog" aria-modal="true" aria-label={t('shell.breadcrumb.workspace')}>
        <div className="workspace-sheet__header"><IconButton label={t('common.close')} variant="quiet" icon={<X aria-hidden="true" />} disabled={holdOpen} onClick={closeWorkspaceSheet} /></div>
        <DeviceMenuSection />
        <DeviceMenuExit />
      </div>
    </div>}

    {pagesOpen && <ActivityWatcher key={`activity-${workspaceStateKey(model)}`} onOpen={openListOf} />}
    {pagesOpen && <ReminderWatcher key={`reminders-${workspaceStateKey(model)}`} onOpen={openListOf} />}
    {pagesOpen && <ArrivalPromptWatcher key={`arrival-${workspaceStateKey(model)}`} run={(object, id, action, version, values) => searchClient.runQuickAction(object, id, action, version, values)} />}

    <main ref={mainRef} id="main-content" className="shell-main"><FilesContext.Provider value={files}>
      {pagesOpen && RefusedImages && <Suspense fallback={null}><RefusedImages routeOf={recordRoute} nameOf={async (object, record) => (await searchClient.getRecord(object, record)).name} onNavigate={navigate} /></Suspense>}
      {pagesOpen && route === moreRoute ? <MoreTab key={workspaceStateKey(model)} tabs={tabs} recycleBin={offersBin} onNavigate={navigate} /> : pagesOpen ? moved === undefined ? <ConflictsProvider key={`conflicts-${workspaceStateKey(model)}`} client={resolvedConflicts}><OnlyHereContext.Provider value={activeWorkspace?.mode === 'local'}><PageContent key={workspaceStateKey(model)} stay={stay} route={route} search={search} model={model} homeApp={homeApp} onNavigate={navigate} contactsClient={contactsClient} usersClient={usersClient} devicesClient={devicesClient} deviceEnergyClient={deviceEnergyClient} objectsClient={objectsClient} dashboardCardsClient={dashboardCardsClient} workspaceCardsClient={workspaceCardsClient} personalWidgetsClient={personalWidgetsClient} tabs={shellFormFactor === 'compact' ? tabs : undefined} opening={opening} /></OnlyHereContext.Provider></ConflictsProvider> : <div className="content-canvas" aria-busy="true" /> : <div className="content-canvas"><header className="page-header"><div><p className="page-header__breadcrumb">{t('shell.breadcrumb.workspace')}</p><h1 tabIndex={-1}>{model.status === 'loading' ? t('shell.state.loading_workspace') : t('shell.state.workspace_features')}</h1></div></header><ShellState model={model} onRetry={onRetry} /></div>}
    </FilesContext.Provider></main>
    {shellFormFactor === 'compact' && model.status === 'ready' && <TabBar layout={tabs.layout} app={currentApp} navigation={model.navigation} route={route} search={search} onNavigate={navigate} />}
  </div></DirectionsProvider></AddressLookupContext.Provider></GuidedCreatesContext.Provider></DraftsContext.Provider></AppearanceProvider>;
}
