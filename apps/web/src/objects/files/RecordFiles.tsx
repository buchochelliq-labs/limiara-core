import {useContext} from 'react';
import {useT} from '../../i18n';
import {isMaskedValue} from '../address';
import {canEditField, isShown, readableFields, type ObjectDescription, type ObjectRecord, type ObjectsClient} from '../api';
import {holdsFiles} from './capture';
import {FilesContext} from './context';
import {PhotosSection} from './PhotosSection';
import {SignatureSection} from './SignatureSection';
import './files.css';

/** The day a record is about: the date the object says it starts, such as 24 December. */
function dateOf(object: ObjectDescription, record: ObjectRecord, format: (date: Date) => string): string | undefined {
  const field = object.fields.find(item => item.apiName === object.calendarStart);
  const value = field && record.values[field.apiName];
  if (typeof value !== 'string') return undefined;
  const date = new Date(field?.type === 'date' ? `${value}T00:00:00` : value);
  return Number.isNaN(date.getTime()) ? undefined : format(date);
}

/** A section for each field of the record that holds files, drawn from the field's type alone. */
export default function RecordFiles({client, object, record, canEdit, onSaved, onChanged}: {
  client: ObjectsClient;
  object: ObjectDescription;
  record: ObjectRecord;
  canEdit: boolean;
  onSaved: (record: ObjectRecord) => void;
  onChanged: () => Promise<ObjectRecord | null>;
}) {
  const t = useT();
  const files = useContext(FilesContext);
  if (!files) return null;
  const fields = readableFields(object.fields).filter(field => holdsFiles(field.type) && isShown(object, field, apiName => record.values[apiName]) && !isMaskedValue(record.values[field.apiName]));
  const fieldLabel = (apiName: string) => apiName === 'name' ? object.nameLabel : object.fields.find(field => field.apiName === apiName)?.label ?? apiName;
  const date = dateOf(object, record, value => t.intl.formatDate(value, {day: 'numeric', month: 'long'}));
  return <>{fields.map(field => {
    const shared = {files, client, object, record, field, canEdit: canEdit && canEditField(field), onSaved, onChanged};
    return field.type === 'photos'
      ? <PhotosSection key={field.apiName} {...shared} />
      : <SignatureSection key={field.apiName} {...shared} date={date} fieldLabel={fieldLabel} />;
  })}</>;
}
