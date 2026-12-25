/** What is asked before an automation is deleted, and said after (ADR 0022 §4). */
import {useT} from '../i18n';
import type {Automation, AutomationTiming, ObjectsClient} from './api';
import {useSectionDelete, type DeleteWords} from './AskedDelete';

const words: DeleteWords = {
  ask: 'objects.manager.delete_automation.ask',
  confirm: 'objects.manager.delete_automation.confirm',
  deleting: 'objects.manager.delete_automation.deleting',
  done: 'objects.manager.delete_automation.done',
  changed: 'objects.manager.delete_automation.changed',
  gone: 'objects.manager.delete_automation.gone',
  denied: 'objects.manager.delete_automation.denied',
  serverOnly: 'objects.manager.delete_automation.server_only',
  noAnswer: 'objects.manager.delete_automation.no_answer',
  failed: 'objects.manager.delete_automation.failed',
  // No plugin keeps an automation: one that came with a plugin is the workspace's to delete.
  refusals: {},
};

/** Whether its runs are queued with the save and happen later (ADR 0022 §6). */
export const background = (timing: AutomationTiming) => timing === 'async' || timing === 'scheduled';

function WhatChanges({automation: {active, timing}}: {automation: Automation}) {
  const t = useT();
  const later = background(timing);
  return <>
    <p>
      {t(active ? 'objects.manager.delete_automation.active' : later ? 'objects.manager.delete_automation.inactive_later' : 'objects.manager.delete_automation.inactive')}
      {later && <> {t('objects.manager.delete_automation.waiting')}</>} {t('objects.manager.delete_automation.past')}
    </p>
    <p>{t('objects.manager.delete_field.undo')}</p>
  </>;
}

/** Deletes an automation of the object. */
export function useAutomationDelete({client, apiName, load, onStart, onReload}: {
  client: Pick<ObjectsClient, 'deleteAutomation'>;
  apiName: string;
  load: {status: 'loading' | 'failed'} | {status: 'ready'; automations: readonly Automation[]};
  onStart: () => void;
  onReload: (automation: Automation) => void;
}) {
  return useSectionDelete<Automation>({
    load,
    items: load.status === 'ready' ? load.automations : undefined,
    keyOf: automation => automation.name,
    nameOf: automation => automation.name,
    words,
    body: automation => <WhatChanges automation={automation} />,
    remove: (automation, signal) => client.deleteAutomation(apiName, automation.name, automation.version, signal),
    onStart,
    onReload,
  });
}
