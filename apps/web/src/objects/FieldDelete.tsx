/** What is asked before a field is deleted, and said after (ADR 0055 §5). */
import {useT} from '../i18n';
import {useOnlyHere} from '../shell/onlyHere';
import {RECYCLE_BIN_RETENTION_DAYS, type FieldDeletionPreview, type ObjectField, type ObjectsClient} from './api';
import {useAskedDelete, type AskedDelete, type DeleteWords} from './AskedDelete';

const words: DeleteWords = {
  ask: 'objects.manager.delete_field.ask',
  confirm: 'objects.manager.delete_field.confirm',
  deleting: 'objects.manager.delete_field.deleting',
  done: 'objects.manager.delete_field.done',
  changed: 'objects.manager.delete_field.changed',
  gone: 'objects.manager.delete_field.gone',
  denied: 'objects.manager.delete_field.denied',
  serverOnly: 'objects.manager.delete_field.server_only',
  noAnswer: 'objects.manager.delete_field.no_answer',
  failed: 'objects.manager.delete_field.failed',
  refusals: {'objects.field_in_use': {id: 'objects.manager.delete_field.in_use', stale: false}},
};

function WhatGoes({preview}: {preview: FieldDeletionPreview | null}) {
  const t = useT();
  const days = RECYCLE_BIN_RETENTION_DAYS;
  // A workspace kept only on this device may erase them later, on its own removal date (ADR 0055 §5).
  const onlyHere = useOnlyHere();
  return <>
    {preview === null && <p>{t(onlyHere ? 'objects.manager.delete_field.unknown_dates' : 'objects.manager.delete_field.unknown', {days})}</p>}
    {preview !== null && preview.files > 0 && <p>{t(onlyHere ? 'objects.manager.delete_field.files_dates' : 'objects.manager.delete_field.files', {count: preview.files, days})}</p>}
    {preview !== null && preview.quickActions > 0 && <p>{t('objects.manager.delete_field.actions', {count: preview.quickActions})}</p>}
    <p>{t('objects.manager.delete_field.values')} {t('objects.manager.delete_field.undo')}</p>
  </>;
}

/** Deletes a field of the object, once it was said what goes with it. */
export function useFieldDelete({client, apiName, fields, onStart, onDone}: {
  client: ObjectsClient;
  apiName: string;
  fields: readonly ObjectField[] | undefined;
  onStart: () => void;
  onDone: (message: string, reload: boolean) => void;
}): AskedDelete<ObjectField> {
  return useAskedDelete<ObjectField, FieldDeletionPreview>({
    kind: 'field',
    items: fields,
    keyOf: field => field.apiName,
    nameOf: field => field.label,
    words,
    check: (field, signal) => client.previewFieldDeletion(apiName, field.apiName, signal),
    checking: 'objects.manager.delete_field.counting',
    body: (_field, preview) => <WhatGoes preview={preview} />,
    remove: (field, signal) => client.deleteField(apiName, field.apiName, field.version, signal),
    onStart,
    onDone,
  });
}
