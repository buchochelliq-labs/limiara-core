import {describe, expect, it} from 'vitest';
import {featuresWithOwnBin, movedRoute, offersRecycleBin} from './navigation';

const contactsPages = [
  {id: 'contacts', label: 'People', route: '/contacts', order: 100},
  {id: 'contacts-organisations', label: 'Organisations', route: '/contacts/organisations', order: 110},
];
const enginePages = [
  {id: 'contacts', label: 'People', route: '/o/platform.contacts:person', order: 100},
  {id: 'contacts-organisations', label: 'Organisations', route: '/o/platform.contacts:organisation', order: 110},
];

describe('Contacts routes after the move to the engine', () => {
  it('stay where they are while Contacts pages serve the workspace', () => {
    for (const route of ['/contacts', '/contacts/people/per000000000001ejq', '/contacts/organisations', '/contacts/organisations/org000000000001ejq/edit']) {
      expect(movedRoute(contactsPages, route)).toBeUndefined();
      expect(movedRoute([], route)).toBeUndefined();
    }
  });

  it('open the same record, or the object home, on the engine pages', () => {
    expect(movedRoute(enginePages, '/contacts')).toBe('/o/platform.contacts:person');
    expect(movedRoute(enginePages, '/contacts/people/new')).toBe('/o/platform.contacts:person');
    expect(movedRoute(enginePages, '/contacts/people/per000000000001ejq')).toBe('/o/platform.contacts:person/per000000000001ejq');
    expect(movedRoute(enginePages, '/contacts/people/per000000000001ejq/edit')).toBe('/o/platform.contacts:person/per000000000001ejq');
    expect(movedRoute(enginePages, '/contacts/organisations')).toBe('/o/platform.contacts:organisation');
    expect(movedRoute(enginePages, '/contacts/organisations/new')).toBe('/o/platform.contacts:organisation');
    expect(movedRoute(enginePages, '/contacts/organisations/org000000000001ejq')).toBe('/o/platform.contacts:organisation/org000000000001ejq');
    expect(movedRoute(enginePages, '/contacts/organisations/org000000000001ejq/edit')).toBe('/o/platform.contacts:organisation/org000000000001ejq');
  });

  it('leave every other route alone', () => {
    for (const route of ['/', '/contactsx', '/contacts/people', '/contacts/people/per1/activity', '/contacts/organisations/org1/people', '/o/platform.contacts:person', '/reports']) {
      expect(movedRoute(enginePages, route)).toBeUndefined();
    }
  });

  it('moves each object only when its own entry points at the engine', () => {
    const peopleOnly = [enginePages[0], contactsPages[1]];
    expect(movedRoute(peopleOnly, '/contacts/people/per1')).toBe('/o/platform.contacts:person/per1');
    expect(movedRoute(peopleOnly, '/contacts/organisations/org1')).toBeUndefined();
  });
});

describe('the workspace’s recycle bin in the menus (ADR 0056)', () => {
  it('is offered to a member who can read an object, in the navigation or in an app', () => {
    const app = (kind: 'object' | 'page') => ({id: 'a', label: 'A', items: [{id: 'i', kind, label: 'I', route: '/o/custom:thing'}]}) as unknown as Parameters<typeof offersRecycleBin>[1];
    expect(offersRecycleBin([])).toBe(false);
    expect(offersRecycleBin(contactsPages)).toBe(false);
    expect(offersRecycleBin(enginePages)).toBe(true);
    expect(offersRecycleBin([], [app('object')].flat() as Parameters<typeof offersRecycleBin>[1])).toBe(true);
    expect(offersRecycleBin([], [app('page')].flat() as Parameters<typeof offersRecycleBin>[1])).toBe(false);
  });

  it('knows whose deleted records are still on their own pages', () => {
    expect(featuresWithOwnBin(contactsPages)).toEqual(['People', 'Organisations']);
    expect(featuresWithOwnBin(enginePages)).toEqual([]);
    expect(featuresWithOwnBin([{id: 'other', label: 'Other', route: '/other', order: 1}])).toEqual([]);
  });
});
