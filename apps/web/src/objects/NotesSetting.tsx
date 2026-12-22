import {useId, useState} from 'react';
import {Alert} from '../components/ui';
import {useT} from '../i18n';
import {ObjectsApiError, type ObjectDescription, type ObjectsClient} from './api';

/**
 * The object's Notes switch in Object Manager (ADR 0051 §4): on by default;
 * turned off, Notes is hidden everywhere and cannot be written, and what
 * records hold is kept for when it is turned on again. Saved at once as
 * `notes_enabled`, with the object's version, by a member who may manage
 * objects.
 */
export function NotesSetting({client, object, onSaved}: {client: Pick<ObjectsClient, 'updateObject'>; object: ObjectDescription; onSaved: (message: string) => void}) {
  const t = useT();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const headingId = useId();
  const hintId = useId();
  const change = async (enabled: boolean) => {
    setSaving(true);
    setError('');
    try {
      await client.updateObject(object.apiName, object.version, {notes_enabled: enabled});
      onSaved(enabled ? t('objects.manager.notes.on') : t('objects.manager.notes.off'));
    } catch (reason) {
      if (reason instanceof ObjectsApiError && reason.reason === 'denied') setError(t('objects.manager.notes.denied'));
      else if (reason instanceof ObjectsApiError && reason.code === 'records.version_conflict') setError(t('objects.manager.notes.conflict'));
      else setError(t('objects.manager.notes.failed'));
    } finally {
      setSaving(false);
    }
  };
  return <section className="object-section" aria-labelledby={headingId} aria-busy={saving || undefined}>
    <h2 id={headingId}>{t('objects.manager.notes.title')}</h2>
    {error && <Alert variant="danger" title={error} />}
    <label className="object-switch">
      <input type="checkbox" role="switch" checked={object.notesEnabled} disabled={saving} aria-describedby={hintId} onChange={event => void change(event.target.checked)} />
      {t('objects.manager.notes.switch')}
    </label>
    <p id={hintId} className="object-form__meta">{t('objects.manager.notes.help')}</p>
  </section>;
}
