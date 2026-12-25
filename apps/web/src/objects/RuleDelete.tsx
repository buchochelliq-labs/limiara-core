/** What is asked before a validation rule is deleted, and said after (ADR 0021 §3). */
import {useT} from '../i18n';
import type {ObjectsClient, ValidationRule} from './api';
import {useSectionDelete, type DeleteWords} from './AskedDelete';

const words: DeleteWords = {
  ask: 'objects.manager.delete_rule.ask',
  confirm: 'objects.manager.delete_rule.confirm',
  deleting: 'objects.manager.delete_rule.deleting',
  done: 'objects.manager.delete_rule.done',
  changed: 'objects.manager.delete_rule.changed',
  gone: 'objects.manager.delete_rule.gone',
  denied: 'objects.manager.delete_rule.denied',
  serverOnly: 'objects.manager.delete_rule.server_only',
  noAnswer: 'objects.manager.delete_rule.no_answer',
  failed: 'objects.manager.delete_rule.failed',
  // The page offers no Delete for a plugin's rule, so it was not one when the page loaded.
  refusals: {'objects.plugin_owned': {id: 'objects.manager.delete_rule.plugin', stale: true}},
};

function WhatChanges({active}: {active: boolean}) {
  const t = useT();
  return <>
    <p>{t(active ? 'objects.manager.delete_rule.active' : 'objects.manager.delete_rule.inactive')} {t('objects.manager.delete_rule.records')}</p>
    <p>{t('objects.manager.delete_field.undo')}</p>
  </>;
}

/** Deletes a validation rule of the object. Nothing else goes with one, so there is nothing to check first. */
export function useRuleDelete({client, apiName, load, onStart, onReload}: {
  client: Pick<ObjectsClient, 'deleteValidationRule'>;
  apiName: string;
  load: {status: 'loading' | 'failed'} | {status: 'ready'; rules: readonly ValidationRule[]};
  onStart: () => void;
  onReload: (rule: ValidationRule) => void;
}) {
  return useSectionDelete<ValidationRule>({
    load,
    items: load.status === 'ready' ? load.rules : undefined,
    keyOf: rule => rule.name,
    nameOf: rule => rule.name,
    words,
    body: rule => <WhatChanges active={rule.active} />,
    remove: (rule, signal) => client.deleteValidationRule(apiName, rule.name, rule.version, signal),
    onStart,
    onReload,
  });
}
