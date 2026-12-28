import {createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode} from 'react';
import {Alert, Button, Modal, Skeleton, TextField} from '../components/ui';
import {quote, useLanguage, useT} from '../i18n';
import {canEditField, engineNamed, formatValue, isShown, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient, type RecordListQuery, type ValidationIssue} from './api';
import {guidedComposite, isCause, MAIN_REFERENCE, type GuidedCreate, type GuidedStep, type PickedRecord, type StepAnswer} from './guided';
import {FieldControl, recordRoute, type DraftValue} from './ObjectPages';
import {toApiValue, toDraftValue} from './formValues';
import {countryFromLocale} from './address';
import {changedFields} from '../drafts/model';
import {createDraftsFor, useDraftList} from '../drafts/lists';
import {useDrafts} from '../drafts/runtime';
import {useFormDraft, type Restored} from '../drafts/useFormDraft';
import {BlockedDraft, CreateDraftChooser, DraftMessages, DraftStatus} from '../drafts/components';
import type {DraftDocument, DraftKey, StoredDraft} from '../drafts/types';
import {guidedDraftStep, readGuidedDraft, restoreGuidedSteps} from './guidedDraft';
import {fieldIssueMessage, issueMessage} from './issues';
import {addressDraftValue, contactFields, contactValues, firstChoice, hasMatchQuery, matchQuery, refill, type ContactChoice, type ContactKind, type MatchQuery} from './contactFill';
import {ContactPickError, createContactPickClient, type ContactAddress, type ContactPickClient, type PickedContact} from '../device/contactPick';
import {inDeviceShell} from '../device/session';
import {AddressFinder, type AreaLine} from '../workspace/AddressFinder';
import {VoiceAnswer, type VoiceCheck, type VoiceField} from './VoiceAnswer';
import type {FoundAddress} from '../workspace/addressLookup';
import {withFoundAddress, type Since} from './foundAddress';
import {SavedAddressesContext} from '../workspace/savedAddresses';
import {savedAddressesFrom} from './savedAddresses';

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

/** `object` is the one the refused record was to be, when the refusal names a record. */
type Problem = {step: string; message: string; issues: ValidationIssue[]; object?: string};
/** A record the guided create made or linked, for the links afterwards. */
type Made = {object: string; id: string; name: string};

/** How long to wait after a keystroke before searching. */
const SEARCH_DELAY_MS = 250;
/** Records shown per object while searching. */
const SEARCH_LIMIT = 5;

/** How long to wait after typing before looking for records a new one may already be. */
const MATCH_DELAY_MS = 400;
/** Records offered as possible matches (ADR 0046 §5). */
const MATCH_LIMIT = 3;

/**
 * The phone's contact picker, for Pick from Contacts: the native shell's,
 * and none in a browser. Tests give their own.
 */
export const ContactPickContext = createContext<ContactPickClient | null>(inDeviceShell() ? createContactPickClient() : null);

/** Whether each picker can be used, asked once. */
const pickAvailable = new WeakMap<ContactPickClient, Promise<boolean>>();

function useContactPick(): ContactPickClient | null {
  const client = useContext(ContactPickContext);
  const [available, setAvailable] = useState(false);
  useEffect(() => {
    if (!client) return;
    let current = true;
    let asked = pickAvailable.get(client);
    if (!asked) {
      asked = client.available().catch(() => false);
      pickAvailable.set(client, asked);
    }
    void asked.then(yes => { if (current) setAvailable(yes); });
    return () => { current = false; };
  }, [client]);
  return available ? client : null;
}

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
  const needsName = !engineNamed(object) && !fields.includes('name') && !Object.prototype.hasOwnProperty.call(values, 'name');
  return needsName ? ['name', ...fields] : fields.filter(field => field !== 'name' || !engineNamed(object));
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
const CountriesChosen = createContext<{has: (key: string) => boolean; add: (key: string) => void; delete: (key: string) => void}>({has: () => false, add: () => undefined, delete: () => undefined});

/**
 * What the address finder knows of the second lines it filled in, by address
 * field of the step shown, kept by the wizard as the countries are: a step
 * left and shown again, or a draft continued, has another finder.
 */
const AreaLines = createContext<{get: (key: string) => AreaLine | undefined; set: (key: string, line: AreaLine | null) => void}>({get: () => undefined, set: () => undefined});

/** Whether a required field has no value; an unticked checkbox is the value false. */
function isEmpty(value: DraftValue | undefined): boolean {
  return value === undefined || (typeof value === 'string' && value.trim() === '') || (Array.isArray(value) && value.every(item => item.trim() === ''));
}

/** What a voice answer's checks found, by `object:key`, and how a step records them (ADR 0051 §3). */
type VoiceChecks = {found: Readonly<Record<string, VoiceCheck>>; onChecked: (fields: readonly VoiceField[]) => (checks: Record<string, VoiceCheck | null>) => void};

/** The fields of one record that a voice answer may fill, as the step shows them, keyed as the step keys their errors. */
function voiceFields(object: ObjectDescription, fields: readonly string[], draft: Draft, fixed: Readonly<Record<string, string>>, prefix: string): VoiceField[] {
  return fields.flatMap((name): VoiceField[] => {
    if (name === 'name') return [{key: `${prefix}name`, label: object.nameLabel, field: null, object}];
    const field = object.fields.find(item => item.apiName === name);
    if (!field || !canEditField(field) || !shownIn(object, field, {...draft, ...fixed})) return [];
    return [{key: `${prefix}${name}`, label: field.label, field, object}];
  });
}

/** The message a voice answer's check found for a field, while the field still holds the value it was for. */
function voiceError(checks: VoiceChecks | undefined, object: ObjectDescription, key: string, value: DraftValue | undefined): string | undefined {
  const found = checks?.found[`${object.apiName}:${key}`];
  return found && JSON.stringify(found.value) === JSON.stringify(value ?? '') ? found.message : undefined;
}

/**
 * A guided create (ADR 0046): one step at a time, in a side panel on a wide
 * screen and full screen on a phone, with nothing made until the member
 * confirms the review. Everything is then made in one composite, all or
 * none, as the member. "Use the full form" is always one tap away.
 */
export function GuidedCreateModal({client, guided, onClose, onFullForm, onNavigate, resume}: {client: ObjectsClient; guided: GuidedCreate; onClose: () => void; onFullForm: () => void; onNavigate: Navigate; resume?: StoredDraft}) {
  // Opening offers this guided create's unsaved drafts first (ADR 0036 §8), above a fresh start.
  const runtime = useDrafts();
  const list = useDraftList();
  const [choice, setChoice] = useState<'pending' | 'new' | StoredDraft>(resume ?? 'pending');
  const drafts = runtime?.status === 'ready' ? createDraftsFor(list.drafts, guided.object, undefined, undefined, guided.id) : [];
  const offering = choice === 'pending' && runtime?.status === 'ready' && list.loaded && drafts.length > 0;
  const chosen = typeof choice === 'object' ? choice : undefined;
  const offer = offering ? <CreateDraftChooser drafts={drafts} expiryDays={runtime.contribution.expiryDays} onContinue={draft => setChoice(draft)} onStartNew={() => setChoice('new')} /> : null;
  return <GuidedWizard key={chosen?.meta.id ?? 'new'} client={client} guided={guided} onClose={onClose} onFullForm={onFullForm} onNavigate={onNavigate} resume={chosen} offer={offer} />;
}

/** A pending value that a later step resolves: the objects a restore waits for. */
function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  let reject: (reason: unknown) => void = () => undefined;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  // A restore that never asks must not report an unhandled rejection.
  promise.catch(() => undefined);
  return {promise, resolve, reject};
}

function GuidedWizard({client, guided, onClose, onFullForm, onNavigate, resume, offer}: {client: ObjectsClient; guided: GuidedCreate; onClose: () => void; onFullForm: () => void; onNavigate: Navigate; resume?: StoredDraft; offer: ReactNode}) {
  const t = useT();
  const [objects, setObjects] = useState<Record<string, ObjectDescription> | 'loading' | 'failed'>('loading');
  const [attempt, setAttempt] = useState(0);
  const [index, setIndex] = useState(0);
  const [states, setStates] = useState<Record<string, StepState>>({});
  const [main, setMain] = useState<Draft>({});
  const [names, setNames] = useState<Record<string, string>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  const savedAddresses = useMemo(() => savedAddressesFrom(client), [client]);
  const [countriesChosen, setCountriesChosen] = useState<ReadonlySet<string>>(() => new Set());
  const chosen = useMemo(() => ({has: (key: string) => countriesChosen.has(key), add: (key: string) => { change(); setCountriesChosen(current => current.has(key) ? current : new Set(current).add(key)); }, delete: (key: string) => { change(); setCountriesChosen(current => new Set([...current].filter(item => item !== key))); }}), [countriesChosen]); // A country chosen is kept in the draft too.
  const [areaLines, setAreaLines] = useState<Readonly<Record<string, AreaLine>>>({});
  const [problem, setProblem] = useState<Problem | null>(null);
  /** What the checks of voice answers found, by object and field (ADR 0051 §3). */
  const [voiceFound, setVoiceFound] = useState<Record<string, VoiceCheck>>({});
  const voiceChecks = useMemo<VoiceChecks>(() => ({
    found: voiceFound,
    onChecked: fields => checks => setVoiceFound(current => {
      const next = {...current};
      for (const [key, check] of Object.entries(checks)) {
        const item = fields.find(entry => entry.key === key);
        if (!item) continue;
        if (check) next[`${item.object.apiName}:${key}`] = check;
        else delete next[`${item.object.apiName}:${key}`];
      }
      return next;
    }),
  }), [voiceFound]);
  /** The address of a contact picked from the phone, offered to the steps after that ask for an address, whether it has been offered, and the steps it filled. */
  const [offered, setOffered] = useState<{address: ContactAddress; from: number; done: boolean; filled: string[]} | null>(null);
  /** The fields the last contact picked filled in, by step (and record), emptied when another is picked. */
  const pickFilled = useRef(new Map<string, string[]>());
  const [saving, setSaving] = useState(false);
  const [done, setDone] = useState<{main: ObjectRecord; made: Made[]} | null>(null);
  const [closing, setClosing] = useState<false | 'discard' | 'draft'>(false);
  const touched = useRef(false);
  // Where the record's fields started, with defaults: a draft keeps only what differs (ADR 0036 §3).
  const start = useRef<Draft>({});
  /** The objects described, and whether one around the main object failed for a reason other than being gone or denied. */
  const loaded = useRef(deferred<{described: Record<string, ObjectDescription>; incomplete: boolean}>());

  useEffect(() => {
    const controller = new AbortController();
    setObjects('loading');
    if (attempt > 0) loaded.current = deferred();
    // The main object must describe; one around it that fails is treated as unusable, as the full form would be.
    Promise.allSettled(namedObjects(guided).map(name => client.describe(name, controller.signal))).then(results => {
      if (controller.signal.aborted) return;
      const described: Record<string, ObjectDescription> = {};
      let incomplete = false;
      for (const result of results) {
        if (result.status === 'fulfilled') described[result.value.apiName] = result.value;
        else if (!(result.reason instanceof ObjectsApiError && (result.reason.reason === 'missing' || result.reason.reason === 'denied'))) incomplete = true;
      }
      const mainDescribed = described[guided.object];
      if (mainDescribed) {
        const asked = guided.steps.filter(entry => entry.kind === 'fields').flatMap(entry => entry.fields);
        // Fields start with their defaults, as on the full form.
        start.current = emptyDraft(mainDescribed, asked);
        setMain(current => ({...start.current, ...current}));
        loaded.current.resolve({described, incomplete});
      } else {
        loaded.current.reject(new ObjectsApiError('unavailable'));
      }
      setObjects(mainDescribed ? described : 'failed');
    }).catch(() => { if (!controller.signal.aborted) { loaded.current.reject(new ObjectsApiError('unavailable')); setObjects('failed'); } });
    return () => controller.abort();
  }, [client, guided, attempt]);

  const steps = guided.steps;
  const step = steps[index];
  const described = typeof objects === 'object' ? objects : undefined;
  // Two steps may each make a place of one kind.
  const ofStep = step?.name ?? '';
  const areas = useMemo(() => ({
    get: (key: string) => areaLines[`${ofStep}/${key}`],
    set: (key: string, line: AreaLine | null) => { change(); setAreaLines(({[`${ofStep}/${key}`]: _, ...others}) => line ? {...others, [`${ofStep}/${key}`]: line} : others); },
  }), [areaLines, ofStep]);
  const mainObject = described?.[guided.object];
  const problemObject = problem?.object ? described?.[problem.object] : undefined;
  const reviewTitle = (target: GuidedStep) => target.kind === 'review' && !target.title ? t('guided.review.title') : target.title;
  const title = done ? guided.label : step ? reviewTitle(step) : guided.label;

  const setState = (name: string, next: StepState) => { change(); setStates(current => ({...current, [name]: next})); };
  const setMainField = (field: string, value: DraftValue) => { change(); setMain(current => ({...current, [field]: value})); };

  /** The fields each part of a step asks, by draft. */
  const mainFields = (target: GuidedStep) => askedFields(mainObject, target.fields).filter(field => field !== 'name' || target.fields.includes('name'));
  const placeFields = (target: GuidedStep) => target.object && target.addressField ? askedFields(described?.[target.object], [target.addressField]) : [];
  const optionalFields = (target: GuidedStep) => target.object ? askedFields(described?.[target.object], target.fields) : [];

  // The draft (ADR 0046 §1, ADR 0036): one per guided create opened, or the one being continued.
  const draftKey = useMemo<DraftKey>(() => resume?.document.key ?? {kind: 'create', object: guided.object, draft: crypto.randomUUID(), guided: guided.id}, [resume, guided]);
  const startedAt = useRef(resume?.document.startedAt ?? Date.now());
  const [stepsDropped, setStepsDropped] = useState<string[]>([]);
  const latest = useRef({main, states, names, index, countriesChosen, areaLines, mainObject});
  latest.current = {main, states, names, index, countriesChosen, areaLines, mainObject};
  const build = (): DraftDocument | null => {
    const current = latest.current;
    const object = current.mainObject;
    if (!object) return null;
    const types = {name: 'text', ...Object.fromEntries(object.fields.map(field => [field.apiName, field.type]))};
    const answered: Record<string, ReturnType<typeof guidedDraftStep>> = {};
    for (const [name, state] of Object.entries(current.states)) if (state.mode !== 'none') answered[name] = guidedDraftStep(state);
    return {
      format: 1,
      key: draftKey,
      object: guided.object,
      objectLabel: object.label,
      fields: changedFields(start.current, current.main, types),
      guided: {id: guided.id, step: steps[current.index]?.name ?? '', steps: answered, names: current.names, countries: [...current.countriesChosen], ...(Object.keys(current.areaLines).length > 0 && {areas: {...current.areaLines}})},
      startedAt: startedAt.current,
      changedAt: Date.now(),
    };
  };
  const apply = async (restored: Restored, draft: StoredDraft) => {
    // The record's fields were checked by the drafts' own restore; the steps are checked here, once the objects are known.
    const {described: known, incomplete} = await loaded.current.promise;
    const object = known[guided.object];
    const saved = readGuidedDraft(draft.document.guided);
    // Steps are checked only against objects described in full: a moment's failure must not drop their answers (ADR 0036 §5).
    if (saved && incomplete) throw new ObjectsApiError('unavailable');
    const result = saved && saved.id === guided.id ? await restoreGuidedSteps({
      client,
      guided,
      described: known,
      saved,
      asked: (target, option, record) => {
        const made = target.createOptions.find(entry => entry.name === option)?.records.find(entry => entry.name === record);
        if (made) return askedFields(known[made.object], made.fields, made.values);
        if (!target.object) return [];
        return target.kind === 'place' ? (target.addressField ? askedFields(known[target.object], [target.addressField]) : []) : askedFields(known[target.object], target.fields);
      },
    }) : null;
    setMain(current => ({...current, ...restored.values}));
    const lookups = Object.fromEntries(Object.entries(restored.lookupNames).map(([field, name]) => [`${object?.apiName ?? guided.object}:${field}`, name]));
    setNames({...(result?.names ?? {}), ...lookups});
    if (result) {
      setStates(result.states);
      setCountriesChosen(new Set(result.countries));
      setAreaLines(result.areas);
      setIndex(result.index);
      setStepsDropped([
        ...(result.dropped.unnamed > 0 ? [t('guided.draft.dropped_some')] : []),
        ...result.dropped.named.map(label => t('guided.draft.not_restored', {label})),
      ]);
    }
    touched.current = true;
  };
  const autosave = useFormDraft({client, draftKey, resume, build, apply});
  function change() { touched.current = true; autosave.changed(); }
  // Moving between steps is kept too, so a continued draft opens where the member was.
  useEffect(() => { if (touched.current) autosave.changed(); }, [index]);

  /** Field errors for the step, before moving on; the server checks everything again. */
  const check = (target: GuidedStep): Record<string, string> => {
    const found: Record<string, string> = {};
    const state = states[target.name] ?? {mode: 'none'};
    const required = (object: ObjectDescription | undefined, fields: readonly string[], draft: Draft, prefix: string) => {
      for (const name of fields) {
        const field = object?.fields.find(item => item.apiName === name);
        // A field the step does not show is not required (ADR 0045 E5).
        const required = name === 'name' || (field?.required === true && object !== undefined && shownIn(object, field, draft));
        if (required && isEmpty(draft[name])) found[`${prefix}${name}`] = t('guided.required');
      }
    };
    if (target.kind === 'pick_or_create' || target.kind === 'place') {
      if (state.mode === 'none') found[''] = t('guided.choose_required');
      if (state.mode === 'create') {
        const option = target.createOptions.find(entry => entry.name === state.option);
        // The option's fixed values count in what it shows, as the server reads them.
        for (const record of option?.records ?? []) required(described?.[record.object], askedFields(described?.[record.object], record.fields, record.values), {...state.drafts[record.name], ...record.values}, `${record.name}.`);
      }
      if (state.mode === 'new' && target.object) required(described?.[target.object], placeFields(target), state.draft, '');
    }
    if (target.kind === 'fields') required(mainObject, mainFields(target), main, '');
    if (target.kind === 'optional_record' && state.mode === 'new' && target.object) required(described?.[target.object], optionalFields(target), state.draft, '');
    return found;
  };

  // A contact's address fills in the first step after it that asks for an address, once, where it is still empty; the member edits it there.
  useEffect(() => {
    if (!offered || !step || !described || index <= offered.from || offered.done) return;
    const country = (key: string) => { if (offered.address.country) chosen.add(key); };
    const state = states[step.name] ?? {mode: 'none'};
    const object = step.object ? described[step.object] : undefined;
    const placeField = object?.fields.find(item => item.apiName === step.addressField);
    // A place being made whose address was emptied (another contact picked) takes the new one, keeping what else was typed.
    if (step.kind === 'place' && step.canCreate && object && placeField && (state.mode === 'none' || (state.mode === 'new' && isEmpty(state.draft[placeField.apiName])))) {
      const draft = state.mode === 'new' ? state.draft : emptyDraft(object, placeFields(step));
      setState(step.name, {mode: 'new', draft: {...draft, [placeField.apiName]: addressDraftValue(placeField, offered.address)}});
      country(`${object.apiName}:${placeField.apiName}`);
      setOffered({...offered, done: true, filled: [step.name]});
    } else if (step.kind === 'fields' && mainObject) {
      const field = mainFields(step).map(name => mainObject.fields.find(item => item.apiName === name)).find(item => item?.type === 'address');
      if (!field) return;
      const empty = isEmpty(main[field.apiName]);
      if (empty) {
        setMainField(field.apiName, addressDraftValue(field, offered.address));
        country(`${mainObject.apiName}:${field.apiName}`);
      }
      setOffered({...offered, done: true, filled: empty ? [step.name] : []});
    }
  }, [index, offered, described]);
  /** Offers a picked contact's address, first emptying the address the last one filled in, as `refill` does a step's fields. */
  const offerAddress = (address: ContactAddress | null) => {
    for (const name of offered?.filled ?? []) {
      const target = steps.find(entry => entry.name === name);
      if (target?.kind === 'place' && target.object && target.addressField) {
        const field = described?.[target.object]?.fields.find(item => item.apiName === target.addressField);
        if (!field) continue;
        change();
        setStates(current => {
          const state = current[name];
          return state?.mode === 'new' ? {...current, [name]: {mode: 'new', draft: {...state.draft, [field.apiName]: toDraftValue(field, undefined)}}} : current;
        });
      } else if (target?.kind === 'fields' && mainObject) {
        const field = mainFields(target).map(item => mainObject.fields.find(entry => entry.apiName === item)).find(item => item?.type === 'address');
        if (field) setMainField(field.apiName, toDraftValue(field, undefined));
      }
    }
    setOffered(address ? {address, from: index, done: false, filled: []} : null);
  };
  /** A contact fills in a `fields` step standing in for a customer step: never the record's own name, which another step asks. */
  const fillMain = (target: GuidedStep, contact: PickedContact, choice: ContactChoice, only?: readonly ContactKind[]) => {
    if (!mainObject) return;
    const fields = mainFields(target);
    const values = contactValues(mainObject, fields, contact, choice, false, only);
    // A new contact empties what the last one filled in; another choice of the same contact changes only its own kind.
    const last = pickFilled.current.get(target.name) ?? [];
    const filled = only ? [] : last;
    pickFilled.current.set(target.name, only ? [...new Set([...last, ...Object.keys(values)])] : Object.keys(values));
    if (Object.keys(values).length > 0 || filled.length > 0) { change(); setMain(current => refill(mainObject, current, filled, values)); }
    for (const name of Object.keys(values)) if (choice.address?.country && mainObject.fields.find(item => item.apiName === name)?.type === 'address') chosen.add(`${mainObject.apiName}:${name}`);
    if (!only || only.includes('address')) offerAddress(choice.address);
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
    // A continued draft can open past a step whose answer was dropped; go back to it first.
    for (const [position, target] of steps.entries()) {
      const found = check(target);
      if (Object.keys(found).length > 0) { setErrors(found); setIndex(position); return; }
    }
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
        // Made: the draft goes (ADR 0036 §4).
        await autosave.clear();
        setDone({main: created, made: [...made, ...picked]});
        return;
      }
      // The step that owns the failing record opens with the error (§6).
      const error = failed.error ?? new ObjectsApiError('unavailable');
      const owner = composite.owners[failed.reference] || ownerOfMainIssue(error.issues);
      setProblem({step: owner, message: failureMessage(error), issues: error.issues, object: composite.operations.find(operation => operation.reference === failed.reference)?.object});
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
    void (async () => {
      // With a draft kept, closing asks whether to keep it; without one, whether to lose what was entered (ADR 0036 §8).
      if (autosave.phase.kind === 'active') {
        await autosave.flush();
        if (autosave.saved && autosave.current) { setClosing('draft'); return; }
      }
      setClosing('discard');
    })();
  };
  const fullForm = () => { void autosave.flush().then(onFullForm); };

  const footer = !done && step && <div className="guided__actions">
    {index > 0 && <Button type="button" variant="secondary" onClick={back} disabled={saving}>{t('guided.back')}</Button>}
    {step.kind === 'review'
      ? <Button type="button" loading={saving} onClick={() => void create()}>{t('guided.create')}</Button>
      : <Button type="button" onClick={next}>{t('guided.next')}</Button>}
    <Button type="button" variant="quiet" onClick={fullForm} disabled={saving}>{t('guided.full_form')}</Button>
  </div>;
  // Whether the draft is saved, as on the full form (ADR 0036 §8): a write that fails is never silent.
  const status = !done && (autosave.phase.kind === 'active' || autosave.phase.kind === 'unavailable') && <div className="guided__draft-status">
    <DraftStatus state={autosave.state} unavailable={autosave.phase.kind === 'unavailable'} maxDrafts={autosave.maxDrafts} />
    {autosave.state.kind === 'failed' && autosave.state.reason === 'other_tab' && <Button type="button" size="small" variant="secondary" onClick={() => void autosave.takeOver()}>{t('guided.draft.take_over')}</Button>}
  </div>;

  return <SavedAddressesContext.Provider value={savedAddresses}><CountriesChosen.Provider value={chosen}><AreaLines.Provider value={areas}><Modal title={title} side onClose={requestClose} busy={saving}>
    <div className="guided" aria-busy={saving || undefined}>
      {closing === 'discard' && <Alert variant="warning" title={t('guided.discard.title')}>
        <p>{t('guided.discard.detail')}</p>
        <div className="guided__actions"><Button type="button" size="small" onClick={() => setClosing(false)}>{t('guided.discard.keep')}</Button><Button type="button" size="small" variant="secondary" onClick={onClose}>{t('guided.discard.close')}</Button></div>
      </Alert>}
      {closing === 'draft' && <Alert variant="info" title={t('guided.draft.title')}>
        <p>{t('guided.draft.detail')}</p>
        <div className="guided__actions"><Button type="button" size="small" onClick={onClose}>{t('guided.draft.keep')}</Button><Button type="button" size="small" variant="secondary" onClick={() => void autosave.discard().then(onClose)}>{t('guided.draft.discard')}</Button><Button type="button" size="small" variant="quiet" onClick={() => setClosing(false)}>{t('guided.draft.back')}</Button></div>
      </Alert>}
      {!done && offer}
      {autosave.phase.kind === 'restoring' && <Skeleton label={t('guided.restoring')} lines={3} />}
      {autosave.phase.kind === 'blocked' && <BlockedDraft onKeep={autosave.keepBlocked} onDiscard={() => void autosave.discard()} />}
      <DraftMessages message={autosave.message} dropped={[...autosave.dropped, ...stepsDropped]} />
      {objects === 'loading' && <Skeleton label={t('guided.loading')} lines={3} />}
      {objects === 'failed' && <Alert variant="danger" title={t('guided.load_failed')}>
        <div className="guided__actions"><Button type="button" size="small" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('guided.retry')}</Button><Button type="button" size="small" variant="quiet" onClick={onFullForm}>{t('guided.full_form')}</Button></div>
      </Alert>}
      {done && <Done done={done} guided={guided} described={described ?? {}} onNavigate={target => { onClose(); onNavigate(target); }} onClose={onClose} />}
      {!done && described && step && autosave.phase.kind !== 'restoring' && <>
        <p className="guided__progress">{t('guided.progress', {current: index + 1, total: steps.length, label: guided.label})}</p>
        <div className="guided__bar" aria-hidden="true">{steps.map((entry, position) => <span key={entry.name} className={position <= index ? 'guided__bar-step guided__bar-step--done' : 'guided__bar-step'} />)}</div>
        {problem?.step === step.name && <Alert variant="danger" title={problem.message}>
          {problem.issues.length > 0 && <ul>{problem.issues.map(issue => <li key={`${issue.field}-${issue.code}`}>{problemObject ? fieldIssueMessage(issue, problemObject, t) : issueMessage(issue, t)}</li>)}</ul>}
        </Alert>}
        {errors[''] && <p className="ui-field__error" role="alert">{errors['']}</p>}
        {offered?.filled.includes(step.name) && <p className="guided__note" role="status">{t('guided.contacts.address_filled')}</p>}
        {(step.kind === 'pick_or_create' || step.kind === 'place') && <ChooseStep key={step.name} client={client} step={step} described={described} checks={voiceChecks} state={states[step.name] ?? {mode: 'none'}} errors={errors} placeFields={placeFields(step)} names={names} onNames={(key, name) => setNames(current => ({...current, [key]: name}))} onChange={next => setState(step.name, next)} onAddress={offerAddress} pickFilled={pickFilled.current} />}
        {step.kind === 'fields' && mainObject && <div className="guided__fields">
          {step.fallback && <p className="guided__note">{t('guided.fallback')}</p>}
          {step.fallback && contactFields(mainObject, mainFields(step), false).length > 0 && <PickFromContacts onPicked={(contact, choice, only) => fillMain(step, contact, choice, only)} />}
          <Fields client={client} object={mainObject} fields={mainFields(step)} draft={main} errors={errors} prefix="" names={names} onNames={(key, name) => setNames(current => ({...current, [key]: name}))} onChange={setMainField} checks={voiceChecks} voice={first => {
            const fields = voiceFields(mainObject, mainFields(step), main, {}, '');
            return <VoiceAnswer key={step.name} client={client} step={step.title} target={{kind: 'fields', fields, onFill: values => { for (const [field, value] of Object.entries(values)) setMainField(field, value); }, onChecked: voiceChecks.onChecked(fields)}}>{first}</VoiceAnswer>;
          }} />
        </div>}
        {step.kind === 'optional_record' && step.object && described[step.object] && <OptionalStep key={step.name} client={client} step={step} checks={voiceChecks} object={described[step.object]} fields={optionalFields(step)} state={states[step.name] ?? {mode: 'none'}} errors={errors} names={names} onNames={(key, name) => setNames(current => ({...current, [key]: name}))} onChange={next => setState(step.name, next)} />}
        {step.kind === 'review' && <Review guided={guided} described={described} states={states} main={main} mainFields={mainFields} placeFields={placeFields} optionalFields={optionalFields} names={names} onChange={goTo} disabled={saving} />}
        {footer}
        {status}
      </>}
    </div>
  </Modal></AreaLines.Provider></CountriesChosen.Provider></SavedAddressesContext.Provider>;
}

/**
 * Whether a step shows `field` of a record being made from `draft` (ADR 0045 E5). A picklist the
 * member has not set yet counts as its default, which the server gives it.
 */
function shownIn(object: ObjectDescription, field: ObjectField, draft: Draft): boolean {
  return isShown(object, field, apiName => draft[apiName] !== undefined ? draft[apiName] : object.fields.find(item => item.apiName === apiName)?.options.find(option => option.default)?.value);
}

/** The inputs for some fields of one record, sharing the record form's controls. */
function Fields({client, object, fields, draft, fixed = {}, errors, prefix, names, findAddress = true, checks, voice, onNames, onChange}: {client: ObjectsClient; object: ObjectDescription; fields: readonly string[]; draft: Draft; fixed?: Readonly<Record<string, string>>; errors: Record<string, string>; prefix: string; names: Record<string, string>; findAddress?: boolean; checks?: VoiceChecks; voice?: (first: ReactNode) => ReactNode; onNames: (key: string, name: string) => void; onChange: (field: string, value: DraftValue) => void}) {
  // A typed address starts in the member's country, without the map
  // position: the step is for what they know.
  const {formatLocale} = useLanguage();
  const countriesChosen = useContext(CountriesChosen);
  const areaLines = useContext(AreaLines);
  const defaultCountry = countryFromLocale(formatLocale);
  const controls = fields.map(name => {
    const key = `${prefix}${name}`;
    if (name === 'name') return <TextField key={key} label={object.nameLabel} required value={String(draft.name ?? '')} error={errors[key]} maxLength={255} onChange={event => onChange('name', event.target.value)} />;
    const field = object.fields.find(item => item.apiName === name);
    // A create option's fixed values count too, over what the member entered.
    if (!field || !shownIn(object, field, {...draft, ...fixed})) return null;
    return <FieldControl key={key} client={client} object={object} field={field} value={draft[name]} error={errors[key] ?? voiceError(checks, object, key, draft[name])} currentName={names[`${object.apiName}:${key}`]} address={{defaultCountry, position: false, find: findAddress, countryChosen: countriesChosen.has(`${object.apiName}:${key}`), onCountryChosen: () => countriesChosen.add(`${object.apiName}:${key}`), areaLine: areaLines.get(`${object.apiName}:${key}`), onAreaLine: line => areaLines.set(`${object.apiName}:${key}`, line)}} onSet={value => onChange(name, value)} onReference={(value, label) => { if (label) onNames(`${object.apiName}:${key}`, label); onChange(name, value); }} />;
  });
  // A voice answer's microphone sits beside the first field shown (ADR 0051 §3).
  const first = controls.findIndex(control => control !== null);
  if (voice && first >= 0) controls[first] = <div key="voice">{voice(controls[first])}</div>;
  return <>{controls}</>;
}

/** A `pick_or_create` or `place` step: find an existing record, or make a new one. */
function ChooseStep({client, step, described, checks, state, errors, placeFields, names, onNames, onChange, onAddress, pickFilled}: {client: ObjectsClient; step: GuidedStep; described: Record<string, ObjectDescription>; checks: VoiceChecks; state: StepState; errors: Record<string, string>; placeFields: string[]; names: Record<string, string>; onNames: (key: string, name: string) => void; onChange: (state: StepState) => void; onAddress: (address: ContactAddress | null) => void; pickFilled: Map<string, string[]>}) {
  const t = useT();
  const countriesChosen = useContext(CountriesChosen);
  const areaLines = useContext(AreaLines);
  // Counts the times the place was started again.
  const [finder, setFinder] = useState(0);
  const searched = (step.kind === 'place' ? [step.object ?? ''] : step.objects).filter(object => described[object]?.access.read);
  /** The fields a contact fills in, per record of a create option. */
  const contactRecords = (option: GuidedStep['createOptions'][number]) => option.records.filter(record => contactFields(described[record.object], askedFields(described[record.object], record.fields, record.values), true).length > 0);
  // A contact fills in the chosen create option, or the first one asking for a person's or organisation's details.
  const fillOption = state.mode === 'create' ? step.createOptions.find(option => option.name === state.option && contactRecords(option).length > 0) : step.createOptions.find(option => contactRecords(option).length > 0);
  const fillFrom = (contact: PickedContact, choice: ContactChoice, only?: readonly ContactKind[]) => {
    if (!fillOption) return;
    const keep = state.mode === 'create' && state.option === fillOption.name ? state.drafts : {};
    const drafts: Record<string, Draft> = {};
    for (const record of fillOption.records) {
      const object = described[record.object];
      const fields = askedFields(object, record.fields, record.values);
      const values = object ? contactValues(object, fields, contact, choice, true, only) : {};
      // A new contact empties what the last one filled in; another choice of the same contact changes only its own kind.
      const key = `${step.name}/${fillOption.name}/${record.name}`;
      const last = pickFilled.get(key) ?? [];
      pickFilled.set(key, only ? [...new Set([...last, ...Object.keys(values)])] : Object.keys(values));
      const draft = keep[record.name] ?? emptyDraft(object, fields);
      drafts[record.name] = object ? refill(object, draft, only ? [] : last, values) : draft;
      for (const name of Object.keys(values)) if (choice.address?.country && object?.fields.find(item => item.apiName === name)?.type === 'address') countriesChosen.add(`${object.apiName}:${record.name}.${name}`);
    }
    onChange({mode: 'create', option: fillOption.name, drafts});
    if (!only || only.includes('address')) onAddress(choice.address);
  };
  if (state.mode === 'pick') {
    const object = described[state.record.object];
    return <div className="guided__chosen">
      <p>{t.rich('guided.chosen', {record: quote(state.record.name), object: quote(object?.label ?? '')})}</p>
      <Button type="button" size="small" variant="secondary" onClick={() => onChange({mode: 'none'})}>{t('guided.change')}</Button>
    </div>;
  }
  const options = step.createOptions;
  const canMakePlace = step.kind === 'place' && step.canCreate && step.object && described[step.object];
  const placeObject = canMakePlace ? described[step.object ?? ''] : undefined;
  const placeField = placeObject?.fields.find(item => item.apiName === step.addressField && item.type === 'address' && placeFields.includes(item.apiName));
  /** An address found on the maps fills in the new place's address, keeping what else was typed; the member checks and edits it. */
  const fillFound = (found: FoundAddress, since?: Since) => {
    if (!placeObject || !placeField) return;
    const country = `${placeObject.apiName}:${placeField.apiName}`;
    const chosen = countriesChosen.has(country);
    const draft = state.mode === 'new' ? state.draft : emptyDraft(placeObject, placeFields);
    if (found.country) countriesChosen.add(country);
    onChange({mode: 'new', draft: {...draft, [placeField.apiName]: withFoundAddress(draft[placeField.apiName], found, since, chosen)}});
  };
  /** Starts the place again: the finder forgets its street with the draft, and the country chosen for it goes. */
  const startAgain = (next: StepState) => {
    if (placeObject && placeField) {
      countriesChosen.delete(`${placeObject.apiName}:${placeField.apiName}`);
      areaLines.set(`${placeObject.apiName}:${placeField.apiName}`, null);
    }
    setFinder(current => current + 1);
    onChange(next);
  };
  return <div className="guided__choose">
    {step.kind === 'pick_or_create' && fillOption && <PickFromContacts onPicked={fillFrom} />}
    {searched.length > 0 && state.mode === 'none' && <RecordSearch client={client} step={step} objects={searched} described={described} onPick={record => onChange({mode: 'pick', record})} />}
    {(options.length > 0 || canMakePlace) && <div className="guided__new" role="group" aria-label={t('guided.or_new')}>
      {searched.length > 0 && state.mode === 'none' && <p className="guided__heading">{t('guided.or_new')}</p>}
      <div className="guided__options">
        {options.map(option => <Button key={option.name} type="button" size="small" variant={state.mode === 'create' && state.option === option.name ? 'primary' : 'secondary'} aria-pressed={state.mode === 'create' && state.option === option.name} onClick={() => onChange({mode: 'create', option: option.name, drafts: Object.fromEntries(option.records.map(record => [record.name, emptyDraft(described[record.object], askedFields(described[record.object], record.fields, record.values))]))})}>{option.label}</Button>)}
        {canMakePlace && <Button type="button" size="small" variant={state.mode === 'new' ? 'primary' : 'secondary'} aria-pressed={state.mode === 'new'} onClick={() => startAgain({mode: 'new', draft: emptyDraft(described[step.object ?? ''], placeFields)})}>{t('guided.place.type')}</Button>}
      </div>
    </div>}
    {(state.mode === 'create' || state.mode === 'new') && searched.length > 0 && <Button type="button" size="small" variant="quiet" onClick={() => startAgain({mode: 'none'})}>{t('guided.search_instead')}</Button>}
    {canMakePlace && placeField && (state.mode === 'none' || state.mode === 'new') && <AddressFinder key={finder} address={state.mode === 'new' ? state.draft[placeField.apiName] : undefined} onFound={fillFound} areaLine={areaLines.get(`${step.object ?? ''}:${placeField.apiName}`)} onAreaLine={line => areaLines.set(`${step.object ?? ''}:${placeField.apiName}`, line)} />}
    {state.mode === 'create' && searched.length > 0 && <Matches client={client} step={step} objects={searched} described={described} query={createQuery(options.find(entry => entry.name === state.option), state.drafts, described)} onPick={record => onChange({mode: 'pick', record})} />}
    {state.mode === 'create' && (() => {
      const option = options.find(entry => entry.name === state.option);
      if (!option) return null;
      // One voice answer fills the option's records, each field by its key `record.field`.
      const spoken = option.records.flatMap(record => {
        const object = described[record.object];
        return object ? voiceFields(object, askedFields(object, record.fields, record.values), state.drafts[record.name] ?? {}, record.values, `${record.name}.`) : [];
      });
      const fill = (values: Record<string, DraftValue>) => {
        const drafts = {...state.drafts};
        for (const [key, value] of Object.entries(values)) {
          const dot = key.indexOf('.');
          const record = key.slice(0, dot);
          drafts[record] = {...drafts[record], [key.slice(dot + 1)]: value};
        }
        onChange({...state, drafts});
      };
      let offered = false;
      return option.records.map(record => {
        const object = described[record.object];
        const fields = askedFields(object, record.fields, record.values);
        if (!object || fields.length === 0) return null;
        const voice = offered ? undefined : (first: ReactNode) => <VoiceAnswer key={`${step.name}/${option.name}`} client={client} step={step.title} target={{kind: 'fields', fields: spoken, onFill: fill, onChecked: checks.onChecked(spoken)}}>{first}</VoiceAnswer>;
        offered = true;
        return <fieldset key={record.name} className="guided__record">
          {option.records.length > 1 && <legend>{object.label}</legend>}
          <Fields client={client} object={object} fields={fields} draft={state.drafts[record.name] ?? {}} fixed={record.values} errors={errors} prefix={`${record.name}.`} names={names} checks={checks} voice={voice} onNames={onNames} onChange={(field, value) => onChange({...state, drafts: {...state.drafts, [record.name]: {...state.drafts[record.name], [field]: value}}})} />
        </fieldset>;
      });
    })()}
    {state.mode === 'new' && step.object && described[step.object] && <div className="guided__record">
      <Fields client={client} object={described[step.object]} fields={placeFields} draft={state.draft} errors={errors} prefix="" names={names} findAddress={!placeField} onNames={onNames} onChange={(field, value) => onChange({mode: 'new', draft: {...state.draft, [field]: value}})} />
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

  return <div className="guided__search">
    {/* A voice answer becomes the search text, and the step searches as if it were typed (ADR 0051 §3). */}
    <VoiceAnswer client={client} step={step.title} target={{kind: 'search', onSearch: setQuery}}>
      <TextField label={t('guided.search_label', {objects: labels})} type="search" value={query} autoComplete="off" onChange={event => setQuery(event.target.value)} />
    </VoiceAnswer>
    <div aria-live="polite">
      {found.status === 'searching' && <p className="guided__note">{t('guided.searching')}</p>}
      {found.status === 'failed' && <p className="ui-field__error">{t('guided.search_failed')}</p>}
      {found.status === 'ready' && found.records.length === 0 && <p className="guided__note">{t('guided.no_matches')}</p>}
    </div>
    {found.status === 'ready' && found.records.length > 0 && <RecordResults step={step} described={described} records={found.records} related={found.related} onPick={onPick} />}
  </div>;
}

/** What tells two results apart: the record a set reads from it, such as a contact's account. */
function resultDetail(step: GuidedStep, record: PickedRecord, related: Record<string, string>): string | undefined {
  for (const set of step.sets) {
    const field = set.fromFields[record.object];
    const value = field ? record.values[field] : undefined;
    if (typeof value === 'string' && related[value]) return related[value];
  }
  return undefined;
}

/** Records to pick, each with its object and what tells it apart. */
function RecordResults({step, described, records, related, onPick}: {step: GuidedStep; described: Record<string, ObjectDescription>; records: PickedRecord[]; related: Record<string, string>; onPick: (record: PickedRecord) => void}) {
  return <ul className="guided__results">
    {records.map(record => {
      const extra = resultDetail(step, record, related);
      return <li key={`${record.object}/${record.id}`}><button type="button" className="guided__result" onClick={() => onPick(record)}>
        <strong>{record.name}</strong>
        <span>{[described[record.object]?.label, extra].filter(Boolean).join(' · ')}</span>
      </button></li>;
    })}
  </ul>;
}

/** What the records a create option makes could already be: the first record's name, phones and emails, then the others'. */
function createQuery(option: GuidedStep['createOptions'][number] | undefined, drafts: Record<string, Draft>, described: Record<string, ObjectDescription>): MatchQuery {
  const query: MatchQuery = {name: '', phones: [], emails: []};
  for (const record of option?.records ?? []) {
    const found = matchQuery(described[record.object], drafts[record.name] ?? {});
    if (!query.name) query.name = found.name;
    query.phones.push(...found.phones.filter(phone => !query.phones.includes(phone)));
    query.emails.push(...found.emails.filter(email => !query.emails.includes(email)));
  }
  return query;
}

/**
 * Matching while making a new record (ADR 0046 §5): once typing pauses,
 * the step's objects are searched as the member, by email and phone (a
 * filter on an indexed field, which matches a phone in any form) and by
 * name, and up to three records it may already be are offered. Choosing
 * one picks it instead; nothing typed is lost until the member does.
 */
function Matches({client, step, objects, described, query, onPick}: {client: ObjectsClient; step: GuidedStep; objects: string[]; described: Record<string, ObjectDescription>; query: MatchQuery; onPick: (record: PickedRecord) => void}) {
  const t = useT();
  const [found, setFound] = useState<{records: PickedRecord[]; related: Record<string, string>} | null>(null);
  const key = JSON.stringify(query);
  const objectsKey = objects.join(',');
  useEffect(() => {
    if (!hasMatchQuery(query)) { setFound(null); return; }
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      const asks = objects.flatMap(object => {
        const description = described[object];
        /** A filter on the object's indexed field of `type` the member reads, or a search for the text. */
        const by = (type: 'email' | 'phone', value: string): RecordListQuery => {
          const field = description?.fields.find(item => item.type === type && item.indexed && item.access?.read !== false);
          return field ? {filters: {[field.apiName]: value}, limit: MATCH_LIMIT} : {search: value, limit: MATCH_LIMIT};
        };
        const queries: RecordListQuery[] = [...query.emails.map(email => by('email', email)), ...query.phones.map(phone => by('phone', phone)), ...(query.name ? [{search: query.name, limit: MATCH_LIMIT}] : [])];
        // One lookup that fails (a filter the object refuses) leaves the others.
        return queries.map(ask => client.listRecords(object, ask, controller.signal).then(page => page.records.map(record => ({object, record}))).catch(() => []));
      });
      void Promise.all(asks).then(groups => {
        if (controller.signal.aborted) return;
        const related: Record<string, string> = {};
        const records: PickedRecord[] = [];
        for (const {object, record} of groups.flat()) {
          if (records.some(item => item.object === object && item.id === record.id)) continue;
          Object.assign(related, record.related);
          records.push({object, id: record.id, name: record.name, values: record.values});
        }
        setFound({records: records.slice(0, MATCH_LIMIT), related});
      });
    }, MATCH_DELAY_MS);
    return () => { controller.abort(); window.clearTimeout(timer); };
  }, [client, objectsKey, key]);
  return <div aria-live="polite">
    {found && found.records.length > 0 && <section className="guided__matches" aria-labelledby={`guided-matches-${step.name}`}>
      <p className="guided__heading" id={`guided-matches-${step.name}`}>{t('guided.matches.title')}</p>
      <p className="guided__note">{t('guided.matches.intro')}</p>
      <RecordResults step={step} described={described} records={found.records} related={found.related} onPick={onPick} />
    </section>}
  </div>;
}

/** An address on one line, for choosing between a contact's addresses. */
function addressLine(address: ContactAddress): string {
  return [address.line1, [address.postcode, address.locality].filter(Boolean).join(' '), address.region, address.country].filter(Boolean).join(', ');
}

/**
 * Pick from Contacts: shown only where the phone has a contact picker.
 * The member picks one contact; the step fills in from it, and nothing is
 * saved until they finish. A contact with several phone numbers, email
 * addresses or addresses fills in the first of each, and the member can
 * choose another.
 */
function PickFromContacts({onPicked}: {onPicked: (contact: PickedContact, choice: ContactChoice, only?: readonly ContactKind[]) => void}) {
  const t = useT();
  const picker = useContactPick();
  const [picking, setPicking] = useState(false);
  const [failure, setFailure] = useState<'busy' | 'failed' | null>(null);
  const [picked, setPicked] = useState<{contact: PickedContact; choice: ContactChoice} | null>(null);
  if (!picker) return null;
  const pick = async () => {
    setPicking(true);
    setFailure(null);
    try {
      const contact = await picker.pick();
      if (!contact) return;
      const choice = firstChoice(contact);
      setPicked({contact, choice});
      onPicked(contact, choice);
    } catch (reason) {
      setFailure(reason instanceof ContactPickError && reason.code === 'contact_pick.busy' ? 'busy' : 'failed');
    } finally {
      setPicking(false);
    }
  };
  const choose = (kind: ContactKind, change: Partial<ContactChoice>) => {
    if (!picked) return;
    const choice = {...picked.choice, ...change};
    setPicked({...picked, choice});
    onPicked(picked.contact, choice, [kind]);
  };
  const labelled = (value: string, label: string) => label ? t('guided.contacts.labelled', {value, label}) : value;
  return <div className="guided__contacts">
    <Button type="button" size="small" variant="secondary" loading={picking} onClick={() => void pick()}>{t('guided.contacts.pick')}</Button>
    {failure && <p className="ui-field__error" role="alert">{t(failure === 'busy' ? 'guided.contacts.busy' : 'guided.contacts.failed')}</p>}
    {picked && <p className="guided__note" role="status">{t('guided.contacts.filled')}</p>}
    {picked && picked.contact.phones.length > 1 && <fieldset className="guided__contact-choice">
      <legend>{t('guided.contacts.phone')}</legend>
      {picked.contact.phones.map((phone, position) => <label key={position} className="object-checkbox"><input type="radio" name="guided-contact-phone" checked={picked.choice.phone === phone.value} onChange={() => choose('phone', {phone: phone.value})} />{labelled(phone.value, phone.label)}</label>)}
    </fieldset>}
    {picked && picked.contact.emails.length > 1 && <fieldset className="guided__contact-choice">
      <legend>{t('guided.contacts.email')}</legend>
      {picked.contact.emails.map((email, position) => <label key={position} className="object-checkbox"><input type="radio" name="guided-contact-email" checked={picked.choice.email === email.value} onChange={() => choose('email', {email: email.value})} />{labelled(email.value, email.label)}</label>)}
    </fieldset>}
    {picked && picked.contact.addresses.length > 1 && <fieldset className="guided__contact-choice">
      <legend>{t('guided.contacts.address')}</legend>
      {picked.contact.addresses.map((address, position) => <label key={position} className="object-checkbox"><input type="radio" name="guided-contact-address" checked={picked.choice.address === address} onChange={() => choose('address', {address})} />{labelled(addressLine(address), address.label)}</label>)}
    </fieldset>}
  </div>;
}

/** An `optional_record` step: the member chooses whether to make it. */
function OptionalStep({client, step, checks, object, fields, state, errors, names, onNames, onChange}: {client: ObjectsClient; step: GuidedStep; checks: VoiceChecks; object: ObjectDescription; fields: string[]; state: StepState; errors: Record<string, string>; names: Record<string, string>; onNames: (key: string, name: string) => void; onChange: (state: StepState) => void}) {
  const t = useT();
  const on = state.mode === 'new';
  return <div className="guided__optional">
    <label className="object-checkbox"><input type="checkbox" checked={on} onChange={event => onChange(event.target.checked ? {mode: 'new', draft: emptyDraft(object, fields)} : {mode: 'none'})} />{t.rich('guided.optional.add', {object: quote(object.label)})}</label>
    {state.mode === 'new' && (() => {
      const draft = state.draft;
      const spoken = voiceFields(object, fields, draft, {}, '');
      return <Fields client={client} object={object} fields={fields} draft={draft} errors={errors} prefix="" names={names} checks={checks} voice={first => <VoiceAnswer key={step.name} client={client} step={step.title} target={{kind: 'fields', fields: spoken, onFill: values => onChange({mode: 'new', draft: {...draft, ...values}}), onChecked: checks.onChecked(spoken)}}>{first}</VoiceAnswer>} onNames={onNames} onChange={(field, value) => onChange({mode: 'new', draft: {...draft, [field]: value}})} />;
    })()}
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
