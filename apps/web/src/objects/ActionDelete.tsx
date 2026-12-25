/** What is asked before a quick action is deleted, and said after (ADR 0032 §5). */
import {useT} from '../i18n';
import type {ObjectsClient, QuickAction} from './api';
import {useSectionDelete, type DeleteWords} from './AskedDelete';

const words: DeleteWords = {
  ask: 'objects.manager.delete_action.ask',
  confirm: 'objects.manager.delete_action.confirm',
  deleting: 'objects.manager.delete_action.deleting',
  done: 'objects.manager.delete_action.done',
  changed: 'objects.manager.delete_action.changed',
  gone: 'objects.manager.delete_action.gone',
  denied: 'objects.manager.delete_action.denied',
  serverOnly: 'objects.manager.delete_action.server_only',
  noAnswer: 'objects.manager.delete_action.no_answer',
  failed: 'objects.manager.delete_action.failed',
  // The page offers no Delete for a plugin's action, so it was not one when the page loaded.
  refusals: {'objects.plugin_owned': {id: 'objects.manager.delete_action.plugin', stale: true}},
};

function WhatChanges({kind}: {kind: QuickAction['kind']}) {
  const t = useT();
  return <>
    <p>{t('objects.manager.delete_action.stops')} {t(kind === 'create' ? 'objects.manager.delete_action.made' : 'objects.manager.delete_action.records')}</p>
    <p>{t('objects.manager.delete_field.undo')}</p>
  </>;
}

/** Deletes a quick action of the object. Nothing else goes with one, so there is nothing to check first. */
export function useActionDelete({client, apiName, load, onStart, onReload}: {
  client: Pick<ObjectsClient, 'deleteQuickAction'>;
  apiName: string;
  load: {status: 'loading' | 'failed'} | {status: 'ready'; actions: readonly QuickAction[]};
  onStart: () => void;
  onReload: (action: QuickAction) => void;
}) {
  return useSectionDelete<QuickAction>({
    load,
    items: load.status === 'ready' ? load.actions : undefined,
    keyOf: action => action.name,
    nameOf: action => action.label,
    words,
    body: action => <WhatChanges kind={action.kind} />,
    remove: (action, signal) => client.deleteQuickAction(apiName, action.name, action.version, signal),
    onStart,
    onReload,
  });
}
