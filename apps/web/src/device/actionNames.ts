import {activeText, type MessageId} from '../i18n';

/** The actions the app marks (`marks.rs` in platform-sync and platform-device), by the name a report carries. */
const known: Readonly<Record<string, MessageId>> = {
  sync_catch_up: 'device.energy.action.sync_catch_up',
  sync_wake: 'device.energy.action.sync_wake',
  sync_renew: 'device.energy.action.sync_renew',
  sync_push: 'device.energy.action.sync_push',
  sync_definitions: 'device.energy.action.sync_definitions',
  sync_pull_change: 'device.energy.action.sync_pull_change',
  local_create: 'device.energy.action.local_create',
  local_open: 'device.energy.action.local_open',
  local_delete: 'device.energy.action.local_delete',
  lock: 'device.energy.action.lock',
  unlock: 'device.energy.action.unlock',
  record_save: 'device.energy.action.record_save',
  record_read: 'device.energy.action.record_read',
  record_list: 'device.energy.action.record_list',
  history: 'device.energy.action.history',
  search: 'device.energy.action.search',
  query: 'device.energy.action.query',
  other_read: 'device.energy.action.other_read',
  other_write: 'device.energy.action.other_write',
  energy_share: 'device.energy.action.energy_share',
};

/** A marked action in the member's language; one this version does not know keeps its own words. */
export function actionName(name: string): string {
  const id = Object.hasOwn(known, name) ? known[name] : undefined;
  if (id) return activeText(id);
  const words = name.replace(/_/g, ' ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}
