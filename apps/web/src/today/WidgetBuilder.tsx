import React, {useEffect, useId, useMemo, useState} from 'react';
import {Plus, Trash} from '@phosphor-icons/react';
import {Alert, Button, Select, Skeleton, TextField} from '../components/ui';
import {useT, type MessageId} from '../i18n';
import type {ObjectDescription, ObjectSummary} from '../objects/api';
import {
  builderFields, comparedPeriod, conditionFits, conditionWithOp, MAX_CONDITIONS, MAX_SHOWN_FIELDS, modelFits, newCondition, operatorsFor, PERIODS, readWidget,
  writeCompareQuery, writeQuery, type BuilderField, type Condition, type ConditionOp, type Period, type WidgetKind, type WidgetModel,
} from './widgetQuery';
import {MAX_WIDGET_LABEL, MAX_WIDGET_QUERY, WidgetError, type PersonalWidget, type PersonalWidgetInput, type WidgetFailure} from './widgets';

export type WidgetBuilderProps = {
  /** The objects the member can read. */
  objects: (signal?: AbortSignal) => Promise<ObjectSummary[]>;
  describe: (apiName: string, signal?: AbortSignal) => Promise<ObjectDescription>;
  /** The widget being changed; a new one when left out. */
  widget?: PersonalWidget;
  onSave: (input: PersonalWidgetInput) => Promise<void>;
  onCancel: () => void;
};

const kinds: readonly WidgetKind[] = ['count', 'list', 'next'];

const opMessages: Record<ConditionOp, MessageId> = {
  me: 'today.widget.op.me', not_me: 'today.widget.op.not_me',
  empty: 'today.widget.op.empty', not_empty: 'today.widget.op.not_empty',
  in: 'today.widget.op.in', not_in: 'today.widget.op.not_in',
  period: 'today.widget.op.period', before: 'today.widget.op.before', after: 'today.widget.op.after',
  is: 'today.widget.op.is', is_not: 'today.widget.op.is_not', contains: 'today.widget.op.contains',
  eq: 'today.widget.op.eq', ne: 'today.widget.op.ne', lt: 'today.widget.op.lt', le: 'today.widget.op.le', gt: 'today.widget.op.gt', ge: 'today.widget.op.ge',
  true: 'today.widget.op.true', false: 'today.widget.op.false',
};

const periodMessages: Record<Period, MessageId> = {
  TODAY: 'today.widget.period.today', YESTERDAY: 'today.widget.period.yesterday', TOMORROW: 'today.widget.period.tomorrow',
  THIS_WEEK: 'today.widget.period.this_week', LAST_WEEK: 'today.widget.period.last_week', NEXT_WEEK: 'today.widget.period.next_week',
  THIS_MONTH: 'today.widget.period.this_month', LAST_MONTH: 'today.widget.period.last_month', NEXT_MONTH: 'today.widget.period.next_month',
  THIS_YEAR: 'today.widget.period.this_year',
  'LAST_N_DAYS:7': 'today.widget.period.last_7_days', 'LAST_N_DAYS:30': 'today.widget.period.last_30_days',
  'NEXT_N_DAYS:7': 'today.widget.period.next_7_days', 'NEXT_N_DAYS:30': 'today.widget.period.next_30_days',
};

/** How a count's comparison is named under its number ("2 yesterday"). */
const compareMessages: Partial<Record<Period, MessageId>> = {
  YESTERDAY: 'today.widget.compare.yesterday', LAST_WEEK: 'today.widget.compare.last_week', LAST_MONTH: 'today.widget.compare.last_month',
};

const standardMessages: Record<string, MessageId> = {
  owner: 'today.widget.field.owner', created_by: 'today.widget.field.created_by', updated_by: 'today.widget.field.updated_by',
  created_at: 'today.widget.field.created_at', updated_at: 'today.widget.field.updated_at',
};

const failureMessages: Record<WidgetFailure, MessageId> = {
  unusable: 'today.widget.error.unusable', invalid: 'today.widget.error.invalid', limit: 'today.widget.error.limit',
  missing: 'today.widget.error.missing', server_only: 'today.widget.error.server_only', unavailable: 'today.widget.error.unavailable',
};

type Loaded<T> = {status: 'loading'} | {status: 'error'} | {status: 'ready'; value: T};

const emptyModel = (kind: WidgetKind, object: string): WidgetModel => ({kind, object, conditions: [], fields: [], order: null, compare: false});

/**
 * Add widget's builder (ADR 0048 §4): what to show, which records, how,
 * and a name. It writes the query text the widget keeps, and reopens a
 * widget it wrote. A widget whose text it cannot read back is shown as
 * text, to delete rather than change.
 */
export function WidgetBuilder({objects, describe, widget, onSave, onCancel}: WidgetBuilderProps) {
  const t = useT();
  const formId = useId();
  const read = useMemo(() => (widget ? readWidget(widget.kind, widget.query, widget.fields, widget.compare?.query) : undefined), [widget]);
  const [model, setModel] = useState<WidgetModel>(() => read ?? emptyModel(widget?.kind ?? 'count', ''));
  const [label, setLabel] = useState(widget?.label ?? '');
  const [list, setList] = useState<Loaded<ObjectSummary[]>>({status: 'loading'});
  const [object, setObject] = useState<Loaded<ObjectDescription> | undefined>();
  const [attempt, setAttempt] = useState(0);
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<WidgetFailure | undefined>();
  const [labelMissing, setLabelMissing] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    setList({status: 'loading'});
    objects(controller.signal)
      .then(found => { if (!controller.signal.aborted) setList({status: 'ready', value: found}); })
      .catch(() => { if (!controller.signal.aborted) setList({status: 'error'}); });
    return () => controller.abort();
  }, [objects, attempt]);

  useEffect(() => {
    if (!model.object) { setObject(undefined); return; }
    const controller = new AbortController();
    setObject({status: 'loading'});
    describe(model.object, controller.signal)
      .then(found => { if (!controller.signal.aborted) setObject({status: 'ready', value: found}); })
      .catch(() => { if (!controller.signal.aborted) setObject({status: 'error'}); });
    return () => controller.abort();
  }, [describe, model.object, attempt]);

  const fields = useMemo(() => (object?.status === 'ready' ? builderFields(object.value) : []), [object]);
  const fieldLabel = (field: BuilderField | undefined, apiName: string) => {
    if (apiName === 'name' && object?.status === 'ready') return object.value.nameLabel;
    const standard = standardMessages[apiName];
    if (standard) return t(standard);
    return field?.label ?? apiName;
  };

  // A widget the builder did not write, or one that no longer fits the
  // object's fields, is shown as its text: deleting it stays possible.
  const unreadable = widget !== undefined && (read === undefined || (object?.status === 'ready' && !modelFits(read, fields)));
  if (widget && unreadable) {
    return <div className="widget-builder">
      <Alert variant="info" title={t('today.widget.as_text.title')}>{t('today.widget.as_text.description')}</Alert>
      <pre className="widget-builder__query">{widget.query}</pre>
      <div className="widget-builder__actions"><Button size="small" variant="secondary" onClick={onCancel}>{t('common.cancel')}</Button></div>
    </div>;
  }

  const update = (change: Partial<WidgetModel>) => { setModel(current => ({...current, ...change})); setFailure(undefined); };
  const setCondition = (index: number, condition: Condition) => update({conditions: model.conditions.map((item, at) => (at === index ? condition : item))});
  const filterable = fields.filter(field => field.filterable && operatorsFor(field.kind).length > 0);
  const shownChoices = fields.filter(field => field.apiName !== 'name');
  const compared = comparedPeriod(model);
  const complete = model.object !== '' && object?.status === 'ready' && model.conditions.every(condition => conditionFits(condition, fields));
  const query = model.object ? writeQuery(model) : '';
  const tooLong = query.length > MAX_WIDGET_QUERY;

  const save = (event: React.FormEvent) => {
    event.preventDefault();
    const name = label.trim();
    if (!name) { setLabelMissing(true); return; }
    if (!complete || saving || tooLong) return;
    const compareQuery = writeCompareQuery(model);
    const compareLabel = compared ? compareMessages[compared] : undefined;
    const input: PersonalWidgetInput = {
      kind: model.kind,
      label: name,
      query,
      fields: model.kind === 'count' ? [] : model.fields,
      compare: compareQuery && compareLabel ? {query: compareQuery, label: t(compareLabel)} : null,
    };
    setSaving(true);
    setFailure(undefined);
    onSave(input)
      .catch(reason => setFailure(reason instanceof WidgetError ? reason.reason : 'unavailable'))
      .finally(() => setSaving(false));
  };

  return <form id={formId} className="widget-builder" onSubmit={save} noValidate aria-busy={saving || undefined}>
    <fieldset className="widget-builder__step">
      <legend>{t('today.widget.step.what')}</legend>
      <div className="widget-builder__kinds" role="radiogroup" aria-label={t.accessibleName('today.widget.step.what')}>
        {kinds.map(kind => <label key={kind} className="widget-builder__kind">
          <input type="radio" name={`${formId}-kind`} value={kind} checked={model.kind === kind}
            onChange={() => update({kind, compare: kind === 'count' ? model.compare : false, fields: kind === 'count' ? [] : model.fields, order: kind === 'count' ? null : model.order})} />
          <span className="widget-builder__kind-name">{t(`today.widget.kind.${kind}` as MessageId)}</span>
          <span className="widget-builder__kind-description">{t(`today.widget.kind.${kind}_description` as MessageId)}</span>
        </label>)}
      </div>
    </fieldset>

    <fieldset className="widget-builder__step">
      <legend>{t('today.widget.step.which')}</legend>
      {list.status === 'loading' && <Skeleton label={t.accessibleName('today.widget.loading')} lines={1} />}
      {list.status === 'error' && <div className="today-card__error"><p role="status">{t('today.widget.load_failed')}</p>
        <Button size="small" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>}
      {list.status === 'ready' && <Select label={t('today.widget.object')} value={model.object} disabled={saving}
        onChange={event => update({...emptyModel(model.kind, event.target.value), compare: false})}>
        <option value="">{t('today.widget.object_choose')}</option>
        {list.value.map(item => <option key={item.apiName} value={item.apiName}>{item.pluralLabel}</option>)}
      </Select>}
      {object?.status === 'loading' && <Skeleton label={t.accessibleName('today.widget.loading')} lines={2} />}
      {object?.status === 'error' && <div className="today-card__error"><p role="status">{t('today.widget.object_failed')}</p>
        <Button size="small" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>}
      {object?.status === 'ready' && <>
        {model.conditions.length === 0
          ? <p className="widget-builder__note">{t('today.widget.conditions_none')}</p>
          : <ol className="widget-builder__conditions" aria-label={t.accessibleName('today.widget.conditions')}>
            {model.conditions.map((condition, index) => <ConditionRow key={index} index={index} condition={condition} fields={filterable} fieldLabel={fieldLabel} disabled={saving}
              onChange={next => setCondition(index, next)}
              onRemove={() => update({conditions: model.conditions.filter((_, at) => at !== index)})} />)}
          </ol>}
        {model.conditions.length < MAX_CONDITIONS && filterable.length > 0 && <Button type="button" size="small" variant="secondary" disabled={saving}
          onClick={() => { const first = filterable[0]; const condition = first ? newCondition(first) : undefined; if (condition) update({conditions: [...model.conditions, condition]}); }}>
          <Plus aria-hidden="true" />{t('today.widget.condition_add')}
        </Button>}
      </>}
    </fieldset>

    {object?.status === 'ready' && <fieldset className="widget-builder__step">
      <legend>{t('today.widget.step.how')}</legend>
      {model.kind === 'count'
        ? (compared
          ? <label className="object-checkbox"><input type="checkbox" checked={model.compare} disabled={saving} onChange={event => update({compare: event.target.checked})} />
            {t('today.widget.compare_with', {period: t(compareMessages[compared] ?? 'today.widget.compare.yesterday')})}</label>
          : <p className="widget-builder__note">{t('today.widget.compare_hint')}</p>)
        : <>
          {Array.from({length: MAX_SHOWN_FIELDS}, (_, slot) => {
            const value = model.fields[slot] ?? '';
            if (slot > model.fields.length) return null;
            return <Select key={slot} label={t('today.widget.shown_field', {position: slot + 1})} value={value} disabled={saving}
              onChange={event => {
                const next = [...model.fields];
                if (event.target.value) next[slot] = event.target.value; else next.splice(slot, 1);
                update({fields: next.filter((item, at) => next.indexOf(item) === at)});
              }}>
              <option value="">{t('today.widget.shown_none')}</option>
              {shownChoices.filter(field => field.apiName === value || !model.fields.includes(field.apiName)).map(field => <option key={field.apiName} value={field.apiName}>{fieldLabel(field, field.apiName)}</option>)}
            </Select>;
          })}
          <div className="widget-builder__order">
            <Select label={t('today.widget.order')} value={model.order?.field ?? ''} disabled={saving}
              onChange={event => update({order: event.target.value ? {field: event.target.value, descending: model.order?.descending ?? false} : null})}>
              <option value="">{t('today.widget.order_none')}</option>
              {fields.filter(field => field.filterable && field.kind !== 'lookup' && field.kind !== 'user' && field.kind !== 'boolean').map(field => <option key={field.apiName} value={field.apiName}>{fieldLabel(field, field.apiName)}</option>)}
            </Select>
            {model.order && <Select label={t('today.widget.direction')} value={model.order.descending ? 'desc' : 'asc'} disabled={saving}
              onChange={event => update({order: model.order ? {...model.order, descending: event.target.value === 'desc'} : null})}>
              <option value="asc">{t('today.widget.direction_asc')}</option>
              <option value="desc">{t('today.widget.direction_desc')}</option>
            </Select>}
          </div>
        </>}
    </fieldset>}

    <fieldset className="widget-builder__step">
      <legend>{t('today.widget.step.name')}</legend>
      <TextField label={t('today.widget.name')} value={label} maxLength={MAX_WIDGET_LABEL} required disabled={saving}
        error={labelMissing && !label.trim() ? t('today.widget.name_missing') : undefined}
        onChange={event => { setLabel(event.target.value); setFailure(undefined); }} />
    </fieldset>

    {tooLong && <p className="today-edit-error" role="alert">{t('today.widget.error.too_long')}</p>}
    {failure && <p className="today-edit-error" role="alert">{t(failureMessages[failure])}</p>}
    <div className="widget-builder__actions">
      <Button type="button" size="small" variant="secondary" onClick={onCancel} disabled={saving}>{t('common.cancel')}</Button>
      <Button type="submit" size="small" disabled={saving || !complete || tooLong} aria-busy={saving || undefined}>{t(widget ? 'today.widget.save' : 'today.widget.create')}</Button>
    </div>
  </form>;
}

function ConditionRow({index, condition, fields, fieldLabel, disabled, onChange, onRemove}: {
  index: number; condition: Condition; fields: BuilderField[]; fieldLabel: (field: BuilderField | undefined, apiName: string) => string;
  disabled: boolean; onChange: (condition: Condition) => void; onRemove: () => void;
}) {
  const t = useT();
  const field = fields.find(item => item.apiName === condition.field);
  const position = index + 1;
  const ops = operatorsFor(field?.kind);
  return <li><fieldset className="widget-builder__condition">
    <legend className="widget-builder__condition-name">{t('today.widget.condition', {position})}</legend>
    <Select label={t('today.widget.condition_field')} value={condition.field} disabled={disabled}
      onChange={event => { const next = fields.find(item => item.apiName === event.target.value); const made = next ? newCondition(next) : undefined; if (made) onChange(made); }}>
      {fields.map(item => <option key={item.apiName} value={item.apiName}>{fieldLabel(item, item.apiName)}</option>)}
    </Select>
    <Select label={t('today.widget.condition_op')} value={condition.op} disabled={disabled}
      onChange={event => onChange(conditionWithOp(condition.field, event.target.value as ConditionOp, condition))}>
      {ops.map(op => <option key={op} value={op}>{t(opMessages[op])}</option>)}
    </Select>
    <ConditionValue condition={condition} field={field} position={position} disabled={disabled} onChange={onChange} />
    <button type="button" className="ui-icon-button ui-icon-button--secondary widget-builder__remove" disabled={disabled}
      aria-label={t.accessibleName('today.widget.condition_remove', {position})} onClick={onRemove}>
      <Trash aria-hidden="true" />
    </button>
  </fieldset></li>;
}

function ConditionValue({condition, field, position, disabled, onChange}: {condition: Condition; field: BuilderField | undefined; position: number; disabled: boolean; onChange: (condition: Condition) => void}) {
  const t = useT();
  const groupId = useId();
  switch (condition.op) {
    case 'in': case 'not_in':
      return <fieldset className="widget-builder__values" aria-describedby={condition.values.length === 0 ? `${groupId}-none` : undefined}>
        <legend>{t('today.widget.condition_values')}</legend>
        {(field?.options ?? []).map(option => <label key={option.value} className="object-checkbox">
          <input type="checkbox" disabled={disabled} checked={condition.values.includes(option.value)}
            onChange={event => onChange({...condition, values: event.target.checked ? [...condition.values, option.value] : condition.values.filter(value => value !== option.value)})} />
          {option.label}
        </label>)}
        {condition.values.length === 0 && <span id={`${groupId}-none`} className="ui-field__error">{t('today.widget.condition_values_none')}</span>}
      </fieldset>;
    case 'period': case 'before': case 'after':
      return <Select label={t('today.widget.condition_value')} value={condition.period} disabled={disabled}
        onChange={event => onChange({...condition, period: event.target.value as Period})}>
        {PERIODS.map(period => <option key={period} value={period}>{t(periodMessages[period])}</option>)}
      </Select>;
    case 'is': case 'is_not': case 'contains':
      return <TextField label={t('today.widget.condition_value')} value={condition.text} disabled={disabled} maxLength={200}
        error={condition.text === '' ? t('today.widget.condition_text_none') : undefined}
        onChange={event => onChange({...condition, text: event.target.value})} />;
    case 'eq': case 'ne': case 'lt': case 'le': case 'gt': case 'ge':
      return <NumberValue condition={condition} position={position} disabled={disabled} onChange={onChange} />;
    default:
      return null;
  }
}

/** A number typed as text: the condition keeps the last number that reads, and says when the text is not one. */
function NumberValue({condition, position, disabled, onChange}: {condition: Extract<Condition, {number: number}>; position: number; disabled: boolean; onChange: (condition: Condition) => void}) {
  const t = useT();
  const [text, setText] = useState(String(condition.number));
  const valid = /^-?\d+(\.\d+)?$/.test(text.trim());
  // Rows are reused when one before is removed: the text follows the condition shown.
  const shown = valid ? Number(text.trim()) : Number.NaN;
  useEffect(() => {
    if (Number.isFinite(condition.number) && condition.number !== shown) setText(String(condition.number));
  }, [condition.number]);
  return <TextField label={t('today.widget.condition_value')} inputMode="decimal" value={text} disabled={disabled}
    error={valid ? undefined : t('today.widget.condition_number_invalid')}
    onChange={event => {
      setText(event.target.value);
      const trimmed = event.target.value.trim();
      onChange(/^-?\d+(\.\d+)?$/.test(trimmed) ? {...condition, number: Number(trimmed)} : {...condition, number: Number.NaN});
    }} />;
}
