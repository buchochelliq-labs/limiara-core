import type {NavigationContribution} from './types';

/** The contribution whose route is the longest prefix of the current route, so nested app routes resolve to the right app. */
export function activeContributionFor(navigation: readonly NavigationContribution[], route: string): NavigationContribution | undefined {
  return navigation
    .filter(item => route === item.route || route.startsWith(`${item.route}/`))
    .sort((left, right) => right.route.length - left.route.length)[0];
}

/**
 * Contacts routes and the engine object whose pages replace them once a
 * workspace's people and organisations are served by the engine (ADR 0035
 * §3). Organisations come first: their routes start with `/contacts` too.
 */
const movedContacts = [
  {id: 'contacts-organisations', from: '/contacts/organisations', records: '/contacts/organisations/'},
  {id: 'contacts', from: '/contacts', records: '/contacts/people/'},
] as const;

/**
 * Where a Contacts route now lives, when the workspace's navigation opens
 * People or Organisations on the generic engine pages: the object's home for
 * a directory or a new record, and the same record (ids are kept across the
 * move) for a record or its edit form. Undefined while Contacts' own pages
 * serve the workspace, and for every other route.
 */
export function movedRoute(navigation: readonly NavigationContribution[], route: string): string | undefined {
  for (const {id, from, records} of movedContacts) {
    if (route !== from && !route.startsWith(`${from}/`)) continue;
    const home = navigation.find(item => item.id === id)?.route;
    if (!home || !home.startsWith('/o/')) return undefined;
    if (!route.startsWith(records)) return route === from ? home : undefined;
    const [record, rest] = route.slice(records.length).split(/\/(.*)/s);
    if (!record || record === 'new') return home;
    if (rest !== undefined && rest !== 'edit') return undefined;
    return `${home}/${record}`;
  }
  return undefined;
}
