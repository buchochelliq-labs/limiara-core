import {createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode} from 'react';
import {Alert, Button, Modal, Skeleton, TextField} from '../components/ui';
import {quote, useLanguage, useT} from '../i18n';
import {canEditField, formatValue, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient, type ValidationIssue} from './api';
import {guidedComposite, isCause, MAIN_REFERENCE, type GuidedCreate, type GuidedStep, type PickedRecord, type StepAnswer} from './guided';
import {FieldControl, recordRoute, type DraftValue} from './ObjectPages';
import {toApiValue, toDraftValue} from './formValues';
import {countryFromLocale} from './address';

type Navigate = (route: string) => void;
type Draft = Record<string, DraftValue>;

/** What the member has answered in one step, as typed. */
type StepState =
  | {mode: 'none'}
  | {mode: 'pick'; record: PickedRecord}
  /** A create option, with one draft per record it makes. */
  | {mode: 'create'; option: string; drafts: Record<string, Draft>}
  /** A new place or optional record. */
  | {mode: 'new'; draft: Draft};

type Problem = {step: string; message: string; issues: ValidationIssue[]};
/** A record the guided create made or linked, for the links afterwards. */
type Made = {object: string; id: string; name: string};

/** How long to wait after a keystroke before searching. */
const SEARCH_DELAY_MS = 250;
/** Records shown per object while searching. */
const SEARCH_LIMIT = 5;

/** Every object a guided create names, so the wizard can describe their fields up front. */
function namedObjects(guided: GuidedCreate): string[] {
  const named = new Set([guided.object]);
  for (const step of guided.steps) {
    for (const object of step.objects) named.add(object);
    if (step.object) named.add(step.object);
    for (const option of step.createOptions) for (const record of option.records) named.add(record.object);
  }
  return [...named];
}

/**
 * The fields asked for a record being made: those listed, with the name
 * first when the engine does not compose it and nothing else sets it.
 */
export function askedFields(object: ObjectDescription | undefined, listed: readonly string[], values: Readonly<Record<string, string>> = {}): string[] {
  if (!object) return [];
  const fields = listed.filter(field => field === 'name' || object.fields.some(item => item.apiName === field && canEditField(item)));
  const needsName = !object.nameFrom && !fields.includes('name') && !Object.prototype.hasOwnProperty.call(values, 'name');
  return needsName ? ['name', ...fields] : fields.filter(field => field !== 'name' || !object.nameFrom);
}

/** The draft fields as the API takes them, leaving out what is empty. */
function apiValues(object: ObjectDescription, fields: readonly string[], draft: Draft): Record<string, unknown> {
  const values: Record<string, unknown> = {};
  for (const name of fields) {
    if (name === 'name') {
      const text = typeof draft.name === 'string' ? draft.name.trim() : '';
      if (text) values.name = text;
      continue;
    }
    const field = object.fields.find(item => item.apiName === name);
    if (!field || !canEditField(field)) continue;
    const value = toApiValue(field, draft[name] ?? '');
    if (value !== null && value !== '' && !(Array.isArray(value) && value.length === 0)) values[name] = value;
  }
  return values;
}

/** A create option's fixed value as the field's API value. */
function literalValue(field: ObjectField | undefined, value: string): unknown {
  if (!field) return value;
  if (field.type === 'boolean') return value === 'true';
  if (field.type === 'number' || field.type === 'currency' || field.type === 'percent') return Number(value);
  if (field.type === 'multi_picklist' || field.type === 'text_list') return [value];
  return value;
}

function emptyDraft(object: ObjectDescription | undefined, fields: readonly string[]): Draft {
  const draft: Draft = {};
  for (const name of fields) {
    const field = object?.fields.find(item => item.apiName === name);
    draft[name] = field ? toDraftValue(field, field.options.find(option => option.default)?.value) : '';
  }
  return draft;
}

/**
 * The address fields whose country the member chose, by record and field,
 * kept by the wizard so the choice outlives a step being left and shown
 * again (an empty choice cannot be told from an untouched address).
 */
const CountriesChosen = createContext<{has: (key: string) => boolean; add: (key: string) => void}>({has: () => false, add: () => undefined});

/** Whether a required field has no value; an unticked checkbox is the value false. */
function isEmpty(value: DraftValue | undefined): boolean {
  return value === undefined || (typeof value === 'string' && value.trim() === '') || (Array.isArray(value) && value.every(item => item.trim() === ''));
}

/**
 * A guided create (ADR 0046): one step at a time, in a side panel on a wide
 * screen and full screen on a phone, with nothing made until the member
 * confirms the review. Everything is then made in one composite, all or
 * none, as the member. "Use the full form" is always one tap away.
 */
export function GuidedCreateModal({client, guided, onClose, onFullForm, onNavigate}: {client: ObjectsClient; guided: GuidedCreate; onClose: () => void; onFullForm: () => void; onNavigate: Navigate}) {
  const t = useT();
  const [objects, setObjects] = useState<Record<string, ObjectDescription> | 'loading' | 'failed'>('loading');
  const [attempt, setAttempt] = useState(0);
  const [index, setIndex] = useState(0);
  const [states, setStates] = useState<Record<string, StepState>>({});
  const [main, setMain] = useState<Draft>({});
  const [names, setNames] = useState<Record<string, string>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [countriesChosen, setCountriesChosen] = useState<ReadonlySet<string>>(() => new Set());
  const chosen = useMemo(() => ({has: (key: string) => countriesChosen.has(key), add: (key: string) => setCountriesChosen(current => current.has(key) ? current : new Set(current).add(key))}), [countriesChosen]);
  const [problem, setProblem] = useState<Problem | null>(null);
  const [saving, setSaving] = useState(false);
  const [done, setDone] = useState<{main: ObjectRecord; made: Made[]} | null>(null);
  const [closing, setClosing] = useState(false);
  const touched = useRef(false);

  useEffect(() => {
    const controller = new AbortController();
    setObjects('loading');
    // The main object must describe; one around it that fails is treated as unusable, as the full form would be.
    Promise.allSettled(namedObjects(guided).map(name => client.describe(name, controller.signal))).then(results => {
      if (controller.signal.aborted) return;
      const described: Record<string, ObjectDescription> = {};
      for (const result of results) if (result.status === 'fulfilled') described[result.value.apiName] = result.value;
      const mainDescribed = described[guided.object];
      if (mainDescribed) {
        const asked = guided.steps.filter(entry => entry.kind === 'fields').flatMap(entry => entry.fields);
        // Fields start with their defaults, as on the full form.
        setMain(current => ({...emptyDraft(mainDescribed, asked), ...current}));
      }
      setObjects(mainDescribed ? described : 'failed');
    }).catch(() => { if (!controller.signal.aborted) setObjects('failed'); });
    return () => controller.abort();
  }, [client, guided, attempt]);

  const steps = guided.steps;
  const step = steps[index];
  const described = typeof objects === 'object' ? objects : undefined;
  const mainObject = described?.[guided.object];
  const reviewTitle = (target: GuidedStep) => target.kind === 'review' && !target.title ? t('guided.review.title') : target.title;
  const title = done ? guided.label : step ? reviewTitle(step) : guided.label;

  const change = () => { touched.current = true; };
  const setState = (name: string, next: StepState) => { change(); setStates(current => ({...current, [name]: next})); };
  const setMainField = (field: string, value: DraftValue) => { change(); setMain(current => ({...current, [field]: value})); };

  /** The fields each part of a step asks, by draft. */
  const mainFields = (target: GuidedStep) => askedFields(mainObject, target.fields).filter(field => field !== 'name' || target.fields.includes('name'));
  const placeFields = (target: GuidedStep) => target.object && target.addressField ? askedFields(described?.[target.object], [target.addressField]) : [];
  const optionalFields = (target: GuidedStep) => target.object ? askedFields(described?.[target.object], target.fields) : [];

  /** Field errors for the step, before moving on; the server checks everything again. */
  const check = (target: GuidedStep): Record<string, string> => {
    const found: Record<string, string> = {};
    const state = states[target.name] ?? {mode: 'none'};
    const required = (object: ObjectDescription | undefined, fields: readonly string[], draft: Draft, prefix: string) => {
      for (const name of fields) {
        const field = object?.fields.find(item => item.apiName === name);
        if ((name === 'name' || field?.required) && isEmpty(draft[name])) found[`${prefix}${name}`] = t('guided.required');
      }
    };
    if (target.kind === 'pick_or_create' || target.kind === 'place') {
      if (state.mode === 'none') found[''] = t('guided.choose_required');
      if (state.mode === 'create') {
        const option = target.createOptions.find(entry => entry.name === state.option);
        for (const record of option?.records ?? []) required(described?.[record.object], askedFields(described?.[record.object], record.fields, record.values), state.drafts[record.name] ?? {}, `${record.name}.`);
      }
      if (state.mode === 'new' && target.object) required(described?.[target.object], placeFields(target), state.draft, '');
    }
    if (target.kind === 'fields') required(mainObject, mainFields(target), main, '');
    if (target.kind === 'optional_record' && state.mode === 'new' && target.object) required(described?.[target.object], optionalFields(target), state.draft, '');
    return found;
  };

  const next = () => {
    if (!step) return;
    const found = check(step);
    setErrors(found);
    if (Object.keys(found).length > 0) return;
    setProblem(null);
    setIndex(value => Math.min(value + 1, steps.length - 1));
  };
  const back = () => { setErrors({}); setProblem(null); setIndex(value => Math.max(value - 1, 0)); };
  const goTo = (name: string) => { setErrors({}); setIndex(Math.max(steps.findIndex(entry => entry.name === name), 0)); };

  const answers = (): Record<string, StepAnswer> => {
    const result: Record<string, StepAnswer> = {};
    for (const target of steps) {
      const state = states[target.name] ?? {mode: 'none'};
      if (state.mode === 'pick') result[target.name] = {kind: 'pick', record: state.record};
      else if (state.mode === 'create') {
        const option = target.createOptions.find(entry => entry.name === state.option);
        const values: Record<string, Record<string, unknown>> = {};
        for (const record of option?.records ?? []) {
          const object = described?.[record.object];
          if (object) values[record.name] = apiValues(object, askedFields(object, record.fields, record.values), state.drafts[record.name] ?? {});
        }
        result[target.name] = {kind: 'create', option: state.option, values};
      } else if (state.mode === 'new' && target.object && described?.[target.object]) {
        const object = described[target.object];
        result[target.name] = {kind: 'new', values: apiValues(object, target.kind === 'place' ? placeFields(target) : optionalFields(target), state.draft)};
      }
    }
    return result;
  };

  const create = async () => {
    if (!mainObject || saving) return;
    const asked = [...new Set(steps.filter(entry => entry.kind === 'fields').flatMap(mainFields))];
    const composite = guidedComposite(guided, answers(), apiValues(mainObject, asked, main), (object, field, value) => literalValue(described?.[object]?.fields.find(item => item.apiName === field), value));
    setSaving(true);
    setProblem(null);
    try {
      const results = await client.composite(composite.operations);
      const failed = results.find(result => result.error && isCause(result.error.code)) ?? results.find(result => result.error);
      if (!failed) {
        const byReference = new Map(results.map(result => [result.reference, result.record]));
        const created = byReference.get(MAIN_REFERENCE);
        if (!created) throw new ObjectsApiError('unavailable');
        const made = composite.operations.filter(operation => operation.reference !== MAIN_REFERENCE).flatMap(operation => {
          const record = byReference.get(operation.reference);
          return record ? [{object: operation.object, id: record.id, name: record.name}] : [];
        });
        const picked = Object.values(states).flatMap(state => state.mode === 'pick' ? [{object: state.record.object, id: state.record.id, name: state.record.name}] : []);
        setDone({main: created, made: [...made, ...picked]});
        return;
      }
      // The step that owns the failing record opens with the error (§6).
      const error = failed.error ?? new ObjectsApiError('unavailable');
      const owner = composite.owners[failed.reference] || ownerOfMainIssue(error.issues);
      setProblem({step: owner, message: failureMessage(error), issues: error.issues});
      goTo(owner);
    } catch (reason) {
      const error = reason instanceof ObjectsApiError ? reason : new ObjectsApiError('unavailable');
      const review = steps[steps.length - 1]?.name ?? '';
      setProblem({step: review, message: failureMessage(error), issues: error.issues});
    } finally {
      setSaving(false);
    }
  };

  /** The step asking a field the main record's error names; the first that asks fields otherwise, or the review. */
  const ownerOfMainIssue = (issues: readonly ValidationIssue[]): string => {
    for (const issue of issues) {
      const asking = steps.find(entry => entry.kind === 'fields' && mainFields(entry).includes(issue.field));
      if (asking) return asking.name;
    }
    return steps.find(entry => entry.kind === 'fields')?.name ?? steps[steps.length - 1]?.name ?? '';
  };

  const failureMessage = (error: ObjectsApiError): string => {
    if (error.reason === 'denied') return t('guided.failed_denied');
    if (error.reason === 'unavailable') return t('guided.failed_unavailable');
    return t('guided.failed');
  };

  const requestClose = () => {
    if (saving) return;
    if (done || !touched.current) { onClose(); return; }
    setClosing(true);
  };

  const footer = !done && step && <div className="guided__actions">
    {index > 0 && <Button type="button" variant="secondary" onClick={back} disabled={saving}>{t('guided.back')}</Button>}
    {step.kind === 'review'
      ? <Button type="button" loading={saving} onClick={() => void create()}>{t('guided.create')}</Button>
      : <Button type="button" onClick={next}>{t('guided.next')}</Button>}
    <Button type="button" variant="quiet" onClick={onFullForm} disabled={saving}>{t('guided.full_form')}</Button>
  </div>;

  return <CountriesChosen.Provider value={chosen}><Modal title={title} side onClose={requestClose} busy={saving}>
    <div className="guided" aria-busy={saving || undefined}>
      {closing && <Alert variant="warning" title={t('guided.discard.title')}>
        <p>{t('guided.discard.detail')}</p>
        <div className="guided__actions"><Button type="button" size="small" onClick={() => setClosing(false)}>{t('guided.discard.keep')}</Button><Button type="button" size="small" variant="secondary" onClick={onClose}>{t('guided.discard.close')}</Button></div>
      </Alert>}
      {objects === 'loading' && <Skeleton label={t('guided.loading')} lines={3} />}
      {objects === 'failed' && <Alert variant="danger" title={t('guided.load_failed')}>
        <div className="guided__actions"><Button type="button" size="small" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('guided.retry')}</Button><Button type="button" size="small" variant="quiet" onClick={onFullForm}>{t('guided.full_form')}</Button></div>
      </Alert>}
      {done && <Done done={done} guided={guided} described={described ?? {}} onNavigate={target => { onClose(); onNavigate(target); }} onClose={onClose} />}
      {!done && described && step && <>
        <p className="guided__progress">{t('guided.progress', {current: index + 1, total: steps.length, label: guided.label})}</p>
        <div className="guided__bar" aria-hidden="true">{steps.map((entry, position) => <span key={entry.name} className={position <= index ? 'guided__bar-step guided__bar-step--done' : 'guided__bar-step'} />)}</div>
        {problem?.step === step.name && <Alert variant="danger" title={problem.message}>
          {problem.issues.length > 0 && <ul>{problem.issues.map(issue => <li key={`${issue.field}-${issue.code}`}>{issue.detail}</li>)}</ul>}
        </Alert>}
        {errors[''] && <p className="ui-field__error" role="alert">{errors['']}</p>}
        {(step.kind === 'pick_or_create' || step.kind === 'place') && <ChooseStep client={client} step={step} described={described} state={states[step.name] ?? {mode: 'none'}} errors={errors} placeFields={placeFields(step)} names={names} onNames={(key, name) => setNames(current => ({...current, [key]: name}))} onChange={next => setState(step.name, next)} />}
        {step.kind === 'fields' && mainObject && <div className="guided__fields">
          {step.fallback && <p className="guided__note">{t('guided.fallback')}</p>}
          <Fields client={client} object={mainObject} fields={mainFields(step)} draft={main} errors={errors} prefix="" names={names} onNames={(key, name) => setNames(current => ({...current, [key]: name}))} onChange={setMainField} />
        </div>}
        {step.kind === 'optional_record' && step.object && described[step.object] && <OptionalStep client={client} object={described[step.object]} fields={optionalFields(step)} state={states[step.name] ?? {mode: 'none'}} errors={errors} names={names} onNames={(key, name) => setNames(current => ({...current, [key]: name}))} onChange={next => setState(step.name, next)} />}
        {step.kind === 'review' && <Review guided={guided} described={described} states={states} main={main} mainFields={mainFields} placeFields={placeFields} optionalFields={optionalFields} names={names} onChange={goTo} disabled={saving} />}
        {footer}
      </>}
    </div>
  </Modal></CountriesChosen.Provider>;
}

/** The inputs for some fields of one record, sharing the record form's controls. */
function Fields({client, object, fields, draft, errors, prefix, names, onNames, onChange}: {client: ObjectsClient; object: ObjectDescription; fields: readonly string[]; draft: Draft; errors: Record<string, string>; prefix: string; names: Record<string, string>; onNames: (key: string, name: string) => void; onChange: (field: string, value: DraftValue) => void}) {
  // A typed address starts in the member's country, without the map
  // position: the step is for what they know.
  const {formatLocale} = useLanguage();
  const countriesChosen = useContext(CountriesChosen);
  const defaultCountry = countryFromLocale(formatLocale);
  return <>{fields.map(name => {
    const key = `${prefix}${name}`;
    if (name === 'name') return <TextField key={key} label={object.nameLabel} required value={String(draft.name ?? '')} error={errors[key]} maxLength={255} onChange={event => onChange('name', event.target.value)} />;
    const field = object.fields.find(item => item.apiName === name);
    if (!field) return null;
    return <FieldControl key={key} client={client} object={object} field={field} value={draft[name]} error={errors[key]} currentName={names[`${object.apiName}:${key}`]} address={{defaultCountry, position: false, countryChosen: countriesChosen.has(`${object.apiName}:${key}`), onCountryChosen: () => countriesChosen.add(`${object.apiName}:${key}`)}} onSet={value => onChange(name, value)} onReference={(value, label) => { if (label) onNames(`${object.apiName}:${key}`, label); onChange(name, value); }} />;
  })}</>;
}

/** A `pick_or_create` or `place` step: find an existing record, or make a new one. */
function ChooseStep({client, step, described, state, errors, placeFields, names, onNames, onChange}: {client: ObjectsClient; step: GuidedStep; described: Record<string, ObjectDescription>; state: StepState; errors: Record<string, string>; placeFields: string[]; names: Record<string, string>; onNames: (key: string, name: string) => void; onChange: (state: StepState) => void}) {
  const t = useT();
  const searched = (step.kind === 'place' ? [step.object ?? ''] : step.objects).filter(object => described[object]?.access.read);
  if (state.mode === 'pick') {
    const object = described[state.record.object];
    return <div className="guided__chosen">
      <p>{t.rich('guided.chosen', {record: quote(state.record.name), object: quote(object?.label ?? '')})}</p>
      <Button type="button" size="small" variant="secondary" onClick={() => onChange({mode: 'none'})}>{t('guided.change')}</Button>
    </div>;
  }
  const options = step.createOptions;
  const canMakePlace = step.kind === 'place' && step.canCreate && step.object && described[step.object];
  return <div className="guided__choose">
    {searched.length > 0 && state.mode === 'none' && <RecordSearch client={client} step={step} objects={searched} described={described} onPick={record => onChange({mode: 'pick', record})} />}
    {(options.length > 0 || canMakePlace) && <div className="guided__new" role="group" aria-label={t('guided.or_new')}>
      {searched.length > 0 && state.mode === 'none' && <p className="guided__heading">{t('guided.or_new')}</p>}
      <div className="guided__options">
        {options.map(option => <Button key={option.name} type="button" size="small" variant={state.mode === 'create' && state.option === option.name ? 'primary' : 'secondary'} aria-pressed={state.mode === 'create' && state.option === option.name} onClick={() => onChange({mode: 'create', option: option.name, drafts: Object.fromEntries(option.records.map(record => [record.name, emptyDraft(described[record.object], askedFields(described[record.object], record.fields, record.values))]))})}>{option.label}</Button>)}
        {canMakePlace && <Button type="button" size="small" variant={state.mode === 'new' ? 'primary' : 'secondary'} aria-pressed={state.mode === 'new'} onClick={() => onChange({mode: 'new', draft: emptyDraft(described[step.object ?? ''], placeFields)})}>{t('guided.place.type')}</Button>}
      </div>
    </div>}
    {(state.mode === 'create' || state.mode === 'new') && searched.length > 0 && <Button type="button" size="small" variant="quiet" onClick={() => onChange({mode: 'none'})}>{t('guided.search_instead')}</Button>}
    {state.mode === 'create' && (() => {
      const option = options.find(entry => entry.name === state.option);
      return option?.records.map(record => {
        const object = described[record.object];
        const fields = askedFields(object, record.fields, record.values);
        if (!object || fields.length === 0) return null;
        return <fieldset key={record.name} className="guided__record">
          {option.records.length > 1 && <legend>{object.label}</legend>}
          <Fields client={client} object={object} fields={fields} draft={state.drafts[record.name] ?? {}} errors={errors} prefix={`${record.name}.`} names={names} onNames={onNames} onChange={(field, value) => onChange({...state, drafts: {...state.drafts, [record.name]: {...state.drafts[record.name], [field]: value}}})} />
        </fieldset>;
      });
    })()}
    {state.mode === 'new' && step.object && described[step.object] && <div className="guided__record">
      <Fields client={client} object={described[step.object]} fields={placeFields} draft={state.draft} errors={errors} prefix="" names={names} onNames={onNames} onChange={(field, value) => onChange({mode: 'new', draft: {...state.draft, [field]: value}})} />
    </div>}
  </div>;
}

/** Search over a step's objects, as the member: only what they can read is found. */
function RecordSearch({client, step, objects, described, onPick}: {client: ObjectsClient; step: GuidedStep; objects: string[]; described: Record<string, ObjectDescription>; onPick: (record: PickedRecord) => void}) {
  const t = useT();
  const [query, setQuery] = useState('');
  const [found, setFound] = useState<{status: 'idle' | 'searching' | 'failed'} | {status: 'ready'; records: PickedRecord[]; related: Record<string, string>}>({status: 'idle'});
  const labels = useMemo(() => objects.map(object => described[object]?.pluralLabel ?? object).join(', '), [objects, described]);

  useEffect(() => {
    const text = query.trim();
    if (!text) { setFound({status: 'idle'}); return; }
    const controller = new AbortController();
    setFound({status: 'searching'});
    const timer = window.setTimeout(() => {
      Promise.all(objects.map(object => client.listRecords(object, {search: text, limit: SEARCH_LIMIT}, controller.signal).then(page => page.records.map(record => ({object, record})))))
        .then(groups => {
          if (controller.signal.aborted) return;
          const related: Record<string, string> = {};
          const records: PickedRecord[] = [];
          for (const {object, record} of groups.flat()) {
            Object.assign(related, record.related);
            records.push({object, id: record.id, name: record.name, values: record.values});
          }
          setFound({status: 'ready', records, related});
        })
        .catch(() => { if (!controller.signal.aborted) setFound({status: 'failed'}); });
    }, SEARCH_DELAY_MS);
    return () => { controller.abort(); window.clearTimeout(timer); };
  }, [client, objects, query]);

  /** What tells two results apart: the record a set reads from it, such as a contact's account. */
  const detail = (record: PickedRecord, related: Record<string, string>): string | undefined => {
    for (const set of step.sets) {
      const field = set.fromFields[record.object];
      const value = field ? record.values[field] : undefined;
      if (typeof value === 'string' && related[value]) return related[value];
    }
    return undefined;
  };

  return <div className="guided__search">
    <TextField label={t('guided.search_label', {objects: labels})} type="search" value={query} autoComplete="off" onChange={event => setQuery(event.target.value)} />
    <div aria-live="polite">
      {found.status === 'searching' && <p className="guided__note">{t('guided.searching')}</p>}
      {found.status === 'failed' && <p className="ui-field__error">{t('guided.search_failed')}</p>}
      {found.status === 'ready' && found.records.length === 0 && <p className="guided__note">{t('guided.no_matches')}</p>}
    </div>
    {found.status === 'ready' && found.records.length > 0 && <ul className="guided__results">
      {found.records.map(record => {
        const extra = detail(record, found.related);
        return <li key={`${record.object}/${record.id}`}><button type="button" className="guided__result" onClick={() => onPick(record)}>
          <strong>{record.name}</strong>
          <span>{[described[record.object]?.label, extra].filter(Boolean).join(' · ')}</span>
        </button></li>;
      })}
    </ul>}
  </div>;
}

/** An `optional_record` step: the member chooses whether to make it. */
function OptionalStep({client, object, fields, state, errors, names, onNames, onChange}: {client: ObjectsClient; object: ObjectDescription; fields: string[]; state: StepState; errors: Record<string, string>; names: Record<string, string>; onNames: (key: string, name: string) => void; onChange: (state: StepState) => void}) {
  const t = useT();
  const on = state.mode === 'new';
  return <div className="guided__optional">
    <label className="object-checkbox"><input type="checkbox" checked={on} onChange={event => onChange(event.target.checked ? {mode: 'new', draft: emptyDraft(object, fields)} : {mode: 'none'})} />{t.rich('guided.optional.add', {object: quote(object.label)})}</label>
    {state.mode === 'new' && <Fields client={client} object={object} fields={fields} draft={state.draft} errors={errors} prefix="" names={names} onNames={onNames} onChange={(field, value) => onChange({mode: 'new', draft: {...state.draft, [field]: value}})} />}
  </div>;
}

/** The review: what each step will do, with Change on each part (§2). */
function Review({guided, described, states, main, mainFields, placeFields, optionalFields, names, onChange, disabled}: {guided: GuidedCreate; described: Record<string, ObjectDescription>; states: Record<string, StepState>; main: Draft; mainFields: (step: GuidedStep) => string[]; placeFields: (step: GuidedStep) => string[]; optionalFields: (step: GuidedStep) => string[]; names: Record<string, string>; onChange: (step: string) => void; disabled: boolean}) {
  const t = useT();
  const mainObject = described[guided.object];
  /** Display text for typed values. */
  const lines = (object: ObjectDescription | undefined, fields: readonly string[], draft: Draft, prefix: string): {label: string; value: string}[] => {
    if (!object) return [];
    return fields.flatMap(name => {
      if (name === 'name') return typeof draft.name === 'string' && draft.name.trim() ? [{label: object.nameLabel, value: draft.name.trim()}] : [];
      const field = object.fields.find(item => item.apiName === name);
      if (!field) return [];
      const value = toApiValue(field, draft[name] ?? '');
      const reference = typeof value === 'string' ? names[`${object.apiName}:${prefix}${name}`] : undefined;
      const text = reference ?? formatValue(field, value);
      return text ? [{label: field.label, value: text}] : [];
    });
  };
  const parts = guided.steps.filter(step => step.kind !== 'review').map(step => {
    const state = states[step.name] ?? {mode: 'none'};
    let summary: ReactNode = null;
    let detail: {label: string; value: string}[] = [];
    if (step.kind === 'fields') detail = lines(mainObject, mainFields(step), main, '');
    else if (state.mode === 'pick') summary = t.rich('guided.review.picked', {record: quote(state.record.name), object: quote(described[state.record.object]?.label ?? '')});
    else if (state.mode === 'create') {
      const option = step.createOptions.find(entry => entry.name === state.option);
      summary = t.rich('guided.review.new', {option: quote(option?.label ?? '')});
      detail = (option?.records ?? []).flatMap(record => lines(described[record.object], askedFields(described[record.object], record.fields, record.values), state.drafts[record.name] ?? {}, `${record.name}.`));
    } else if (state.mode === 'new' && step.object) {
      summary = t.rich('guided.review.new', {option: quote(described[step.object]?.label ?? '')});
      detail = lines(described[step.object], step.kind === 'place' ? placeFields(step) : optionalFields(step), state.draft, '');
    } else summary = t('guided.review.nothing');
    return {step, summary, detail};
  });
  return <div className="guided__review">
    <p className="guided__note">{t('guided.review.intro')}</p>
    <ul className="guided__parts">
      {parts.map(({step, summary, detail}) => <li key={step.name} className="guided__part">
        <div className="guided__part-head">
          <h3>{step.title}</h3>
          <Button type="button" size="small" variant="quiet" disabled={disabled} onClick={() => onChange(step.name)} aria-label={t.accessibleName('guided.change_step', {step: step.title})}>{t('guided.change')}</Button>
        </div>
        {summary && <p>{summary}</p>}
        {detail.length > 0 && <dl>{detail.map((line, position) => <div key={position}><dt>{line.label}</dt><dd>{line.value}</dd></div>)}</dl>}
      </li>)}
    </ul>
  </div>;
}

/** After creating: links to what was made. */
function Done({done, guided, described, onNavigate, onClose}: {done: {main: ObjectRecord; made: Made[]}; guided: GuidedCreate; described: Record<string, ObjectDescription>; onNavigate: Navigate; onClose: () => void}) {
  const t = useT();
  const links: Made[] = [{object: guided.object, id: done.main.id, name: done.main.name}, ...done.made];
  return <div className="guided__done">
    <Alert variant="success" title={t('guided.done', {record: done.main.name})} />
    <ul className="guided__links">
      {links.map(({object, id, name}) => <li key={`${object}/${id}`}>
        <a href={recordRoute(object, id)} onClick={event => { event.preventDefault(); onNavigate(recordRoute(object, id)); }}>{name}</a>
        <span>{described[object]?.label ?? ''}</span>
      </li>)}
    </ul>
    <div className="guided__actions"><Button type="button" variant="secondary" onClick={onClose}>{t('common.close')}</Button></div>
  </div>;
}
