import {draftsContributionFromApi, type DraftsContribution} from '../drafts/types';
import {guidedCreatesFromApi, type GuidedCreate} from '../objects/guided';
import {themesFromApi, type ThemesContribution} from '../themes/contributions';
import type {AppCardContribution, AppCardPresentation, AppContribution, AppItemContribution, AppItemKind, AppItemView, NavigationContribution, SessionUser, ShellViewModel, Workspace} from './types';

type ApiProblem = {detail?: string; status?: number};

const fixtureWorkspaces: Workspace[] = [
  {id: '018f0000-0000-7000-8000-000000000001', name: 'Northstar Services'},
  {id: '018f0000-0000-7000-8000-000000000002', name: 'Riverview Property Group'},
];

export const fixtureUser: SessionUser = {id: 'local-user', displayName: 'Hannah Carter', role: 'Administrator'};

export const fixtureNavigation: NavigationContribution[] = [
  {id: 'contacts', label: 'People', route: '/contacts', icon: 'people', order: 100},
  {id: 'contacts-organisations', label: 'Organisations', route: '/contacts/organisations', icon: 'organisations', order: 110},
];

export class WorkspaceRequestSequence {
  private latest = 0;

  begin() {
    this.latest += 1;
    return this.latest;
  }

  isCurrent(sequence: number) {
    return sequence === this.latest;
  }
}

async function api<T>(path: string, signal?: AbortSignal): Promise<T> {
  const response = await fetch(`/api/v1${path}`, {headers: {'content-type': 'application/json'}, signal});
  if (!response.ok) {
    const problem = await response.json().catch(() => ({})) as ApiProblem;
    throw {...problem, status: response.status};
  }
  try {
    return await response.json() as T;
  } catch (reason) {
    // It answered, but not with this API's answer: a network's sign-in page, say.
    // A connection that broke off part of the way is another kind of error.
    if (reason instanceof SyntaxError) throw {code: 'response.invalid', status: response.status};
    throw reason;
  }
}

/** How long the workspace's features may take to arrive, before the read counts as not answered. */
export const FEATURES_READ_MS = 10_000;

/** Ends `read` after `ms`, or with `signal`, also where its request does not listen to being ended. */
function within<T>(ms: number, signal: AbortSignal | undefined, read: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const controller = new AbortController();
  return new Promise<T>((resolve, reject) => {
    const end = () => { controller.abort(); reject(new DOMException('The read was ended.', 'AbortError')); };
    const timer = setTimeout(end, ms);
    if (signal?.aborted) end();
    signal?.addEventListener('abort', end);
    read(controller.signal).then(resolve, reject).finally(() => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', end);
    });
  });
}

export async function loadShellContext(signal?: AbortSignal): Promise<{workspaces: Workspace[]; user: SessionUser}> {
  try {
    const [workspaceResult, userResult] = await Promise.all([
      api<{data: Workspace[]}>('/workspaces', signal),
      api<{user: {id: string; display_name: string}}>('/me', signal),
    ]);
    return {
      workspaces: workspaceResult.data,
      user: {id: userResult.user.id, displayName: userResult.user.display_name, role: 'Administrator'},
    };
  } catch (error) {
    if (signal?.aborted) throw error;
    if (import.meta.env.DEV) return {workspaces: fixtureWorkspaces, user: fixtureUser};
    throw error;
  }
}

/**
 * What the contribution endpoint activates. `routeContext` is true only
 * when the host takes the shell's route messages (ADR 0034 §9); the
 * server's contributions never say so, so it is left out there.
 */
export type WorkspaceActivation = {navigation: NavigationContribution[]; permissions: string[]; revision: string; routeContext?: true; syncConflicts?: true; drafts: DraftsContribution | null; apps: AppContribution[]; guidedCreates: GuidedCreate[]; themes: ThemesContribution};

type ContributionResponse = {navigation: NavigationContribution[]; permissions: string[]; revision: string; route_context?: unknown; sync_conflicts?: unknown; drafts?: unknown; apps?: unknown; guided_creates?: unknown; themes?: unknown};

const itemKinds: readonly AppItemKind[] = ['object', 'report', 'reports'];
const itemViews: readonly AppItemView[] = ['list', 'board', 'calendar'];
const cardPresentations: readonly AppCardPresentation[] = ['list', 'count', 'next', 'report'];
/**
 * The most cards an app's Today holds: the eight its manifest may list
 * (`ManifestError::InvalidApp`), the ten reports the workspace may add
 * (`MAX_APP_REPORT_CARDS`) and the thirty widgets a member may make of
 * their own (`MAX_PERSONAL_WIDGETS`, ADR 0048 §5), which come last.
 */
const MAX_APP_CARDS = 8 + 10 + 30;
const isText = (value: unknown, max = 400): value is string => typeof value === 'string' && value.length > 0 && value.length <= max;
/**
 * An in-app route: one path on this origin, never another origin or a script
 * URL. Whitespace and control characters are refused outright: browsers drop
 * tabs and newlines from URLs, which would turn "/\t/host" into "//host".
 */
export const isLocalRoute = (value: unknown): value is string => isText(value, 2000) && value.startsWith('/') && !value.startsWith('//') && !value.includes('\\') && !/[\s\p{Cc}\p{Cf}]/u.test(value);

function appItemFromApi(value: unknown): AppItemContribution | undefined {
  if (typeof value !== 'object' || value === null) return undefined;
  const item = value as Record<string, unknown>;
  const kind = itemKinds.find(known => known === item.kind);
  if (!kind || !isText(item.id) || !isText(item.label) || !isLocalRoute(item.route)) return undefined;
  const view = itemViews.find(known => known === item.view);
  return {
    id: item.id,
    kind,
    label: item.label,
    route: item.route,
    ...(isText(item.object) ? {object: item.object} : {}),
    ...(view ? {view} : {}),
  };
}

/** What a card id of a report the workspace added to an app starts with. */
export const WORKSPACE_CARD_PREFIX = '@report:';

/** The report a workspace card shows, from its id, or `undefined` for any other card. */
export function workspaceCardReport(id: string): string | undefined {
  if (!id.startsWith(WORKSPACE_CARD_PREFIX)) return undefined;
  const report = id.slice(WORKSPACE_CARD_PREFIX.length);
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(report) ? report : undefined;
}

/** The prefix of a member's own widget's card id (`PERSONAL_WIDGET_PREFIX`). */
export const PERSONAL_WIDGET_PREFIX = '@widget:';

/** The widget a member's own card shows, from its id, or `undefined` for any other card. */
export function personalWidgetId(id: string): string | undefined {
  if (!id.startsWith(PERSONAL_WIDGET_PREFIX)) return undefined;
  const widget = id.slice(PERSONAL_WIDGET_PREFIX.length);
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(widget) ? widget : undefined;
}

/**
 * The cards of an app's Today home (ADR 0041 §5), in the host's order, as
 * inert data: a card of an unexpected shape, or one listed twice, is
 * dropped. A route that is not a path on this origin is treated as none.
 */
export function appCardsFromApi(value: unknown): AppCardContribution[] {
  if (!Array.isArray(value)) return [];
  const cards: AppCardContribution[] = [];
  for (const entry of value) {
    if (typeof entry !== 'object' || entry === null) continue;
    const card = entry as Record<string, unknown>;
    const presentation = cardPresentations.find(known => known === card.presentation);
    if (!presentation || !isText(card.id, 200) || !card.id.includes(':') || !isText(card.plugin, 200) || !isText(card.label, 200)) continue;
    if (cards.some(known => known.id === card.id)) continue;
    cards.push({
      id: card.id,
      plugin: card.plugin,
      label: card.label,
      presentation,
      route: isLocalRoute(card.route) ? card.route : null,
      ...(isText(card.description) ? {description: card.description} : {}),
      ...(card.workspace === true && workspaceCardReport(card.id) ? {workspace: true as const} : {}),
      ...(card.personal === true && personalWidgetId(card.id) ? {personal: true as const, ...(card.available === false ? {available: false as const} : {})} : {}),
    });
    if (cards.length === MAX_APP_CARDS) break;
  }
  return cards;
}

/**
 * The apps a contribution response carries (ADR 0041 §6), as inert data: an
 * app or item of an unexpected shape is dropped, and an app left with no item
 * is not offered.
 */
export function appsFromApi(value: unknown): AppContribution[] {
  if (!Array.isArray(value)) return [];
  const apps: AppContribution[] = [];
  for (const entry of value) {
    if (typeof entry !== 'object' || entry === null) continue;
    const app = entry as Record<string, unknown>;
    if (!isText(app.id) || !isText(app.label) || !isText(app.icon, 40) || !Array.isArray(app.items)) continue;
    const items = app.items.map(appItemFromApi).filter((item): item is AppItemContribution => item !== undefined);
    if (items.length === 0 || apps.some(known => known.id === app.id)) continue;
    const cards = appCardsFromApi(app.cards);
    apps.push({id: app.id, label: app.label, icon: app.icon, items, ...(isText(app.description) ? {description: app.description} : {}), ...(cards.length > 0 ? {cards} : {})});
  }
  return apps;
}

export async function loadWorkspaceNavigation(workspaceId: string, signal?: AbortSignal): Promise<WorkspaceActivation> {
  const result = await within(FEATURES_READ_MS, signal, ending => api<ContributionResponse>(`/workspaces/${workspaceId}/ui/contributions`, ending));
  return {
    navigation: result.navigation.slice().sort((a, b) => (a.order ?? 0) - (b.order ?? 0)),
    permissions: [...result.permissions].sort(),
    revision: result.revision,
    drafts: draftsContributionFromApi(result.drafts),
    apps: appsFromApi(result.apps),
    guidedCreates: guidedCreatesFromApi(result.guided_creates),
    themes: themesFromApi(result.themes),
    ...(result.route_context === true ? {routeContext: true as const} : {}),
    // Only a device replica holds sync conflicts for review (ADR 0036 slice 2).
    ...(result.sync_conflicts === true ? {syncConflicts: true as const} : {}),
  };
}

export function shellFixture(status: ShellViewModel['status']): ShellViewModel {
  const base: ShellViewModel = {
    status,
    workspaces: fixtureWorkspaces,
    activeWorkspaceId: fixtureWorkspaces[0].id,
    navigation: fixtureNavigation,
    permissions: [
      'contacts.organisations.custom-fields.read',
      'contacts.organisations.read',
      'contacts.organisations.write',
      'contacts.people.custom-fields.read',
      'contacts.people.read',
      'contacts.people.write',
      'contacts.settings.manage',
    ],
    activationRevision: 'fixture-contacts-enabled',
    user: fixtureUser,
  };
  if (status === 'empty') return {...base, navigation: [], permissions: [], message: 'no-features'};
  if (status === 'denied') return {...base, navigation: [], permissions: [], message: 'denied'};
  if (status === 'error') return {...base, navigation: [], permissions: [], message: 'load-failed'};
  if (status === 'loading') return {...base, navigation: [], permissions: []};
  return base;
}
