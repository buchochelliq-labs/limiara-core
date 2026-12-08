import type {Page} from '@playwright/test';

// The shell API answered with fixtures, as the server answers it for one
// member: the apps are already resolved and filtered (ADR 0041 §6), so the
// browser never sees an app or item the member cannot use.
export const workspaces = [
  {id: '018f0000-0000-7000-8000-000000000001', name: 'Northstar Services'},
  {id: '018f0000-0000-7000-8000-000000000002', name: 'Riverview Property Group'},
];

const lead = {id: 'objects.platform.sales:lead', kind: 'object', label: 'Leads', route: '/o/platform.sales:lead', object: 'platform.sales:lead'};
const opportunities = {id: 'objects.platform.sales:opportunity', kind: 'object', label: 'Opportunities', route: '/o/platform.sales:opportunity', object: 'platform.sales:opportunity'};
const board = {id: 'objects.platform.sales:opportunity.board', kind: 'object', label: 'Opportunities', route: '/o/platform.sales:opportunity?view=board', object: 'platform.sales:opportunity', view: 'board'};
const pipeline = {id: 'reports.platform.sales:open_pipeline_by_stage', kind: 'report', label: 'Open pipeline by stage', route: '/reports/0190a000-0000-7000-8000-000000000001'};
const reports = {id: 'reports', kind: 'reports', label: 'Reports', route: '/reports'};

export const salesApp = {id: 'platform.sales:sales', label: 'Sales', description: 'Leads, opportunities and pipeline', icon: 'sales', items: [lead, opportunities, board, pipeline, reports]};

// Opportunities are left out of the workspace's own navigation, so only the
// Sales app reaches them: a deep link to one switches to Sales.
const navigation = [
  {id: 'contacts', label: 'People', route: '/contacts', icon: 'people', order: 100},
  {id: 'contacts-organisations', label: 'Organisations', route: '/contacts/organisations', icon: 'organisations', order: 110},
  {id: 'objects.platform.sales:lead', label: 'Leads', route: '/o/platform.sales:lead', icon: 'cube', order: 1000},
  {id: 'reports', label: 'Reports', route: '/reports', icon: 'reports', order: 5000},
];

export type Member = 'sales' | 'leads-only' | 'no-apps' | 'nothing' | 'denied';

/** What the contribution endpoint answers for each kind of member. */
function contributions(member: Member) {
  const base = {permissions: ['contacts.people.read', 'contacts.organisations.read'], revision: `fixture-${member}`};
  switch (member) {
    case 'sales': return {...base, navigation, apps: [salesApp]};
    // Without read on opportunities, the host leaves out their items and the report on them.
    case 'leads-only': return {...base, navigation: navigation.filter(item => !item.id.includes('opportunity')), apps: [{...salesApp, items: [lead, reports]}]};
    // A workspace whose plugins declare no app.
    case 'no-apps': return {...base, navigation: navigation.slice(0, 2), apps: []};
    case 'nothing': return {...base, navigation: [], permissions: [], apps: []};
    case 'denied': return undefined;
  }
}

export async function stubAppsApi(page: Page, member: Member, options: {delayContributions?: number} = {}) {
  await page.route('**/api/v1/**', async route => {
    const path = new URL(route.request().url()).pathname;
    if (path === '/api/v1/workspaces') return route.fulfill({json: {data: workspaces}});
    if (path === '/api/v1/me') return route.fulfill({json: {user: {id: 'local-user', display_name: 'Hannah Carter'}}});
    if (/^\/api\/v1\/workspaces\/[^/]+\/ui\/contributions$/.test(path)) {
      if (options.delayContributions) await new Promise(resolve => setTimeout(resolve, options.delayContributions));
      const body = contributions(member);
      return body ? route.fulfill({json: body}) : route.fulfill({status: 403, json: {status: 403, code: 'auth.forbidden', detail: 'forbidden'}});
    }
    return route.fulfill({status: 404, json: {status: 404, code: 'resource.unavailable', detail: 'the requested resource is unavailable'}});
  });
}
