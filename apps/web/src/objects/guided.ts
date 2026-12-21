/**
 * Guided creates (ADR 0046): what the UI contributions serve, read as inert
 * data, and the one composite request a finished guided create sends.
 *
 * The server has already left out what the member cannot use (§8): steps,
 * create options and fields they may not create or set. The wizard only
 * asks for what is served, and every operation is checked again as the
 * member when the composite runs (§6), so nothing here grants anything.
 */

export type GuidedStepKind = 'pick_or_create' | 'place' | 'fields' | 'optional_record' | 'review';

/** A main-record field a step sets from what it picked or made. */
export type GuidedSet = {
  /** The main record's field. */
  field: string;
  /** The step whose record the value comes from. */
  step: string;
  /** `id`, a field of that record, or the name of a record the step's create option makes. */
  part: string;
  /** The field to read, per object of that step; empty for the record's own id. */
  fromFields: Record<string, string>;
};

export type GuidedCreateRecord = {name: string; object: string; fields: string[]; values: Record<string, string>};
export type GuidedCreateOption = {name: string; label: string; records: GuidedCreateRecord[]};

export type GuidedStep = {
  name: string;
  kind: GuidedStepKind;
  title: string;
  /** What a `pick_or_create` step searches. */
  objects: string[];
  /** What a `place` or `optional_record` step makes. */
  object?: string;
  addressField?: string;
  /** An `optional_record` step's lookup to the record being made: its record is made after it, pointing at it. */
  mainField?: string;
  /** Whether a `place` step may make a new record. */
  canCreate: boolean;
  fields: string[];
  createOptions: GuidedCreateOption[];
  sets: GuidedSet[];
  /** A `fields` step standing in for a step whose objects are not in service. */
  fallback: boolean;
};

export type GuidedCreate = {id: string; plugin: string; label: string; object: string; steps: GuidedStep[]};

/** As the plugin contract bounds them (ADR 0046 §2), with room for the added review. */
const MAX_GUIDED_CREATES = 64;
const MAX_STEPS = 8;
const MAX_STEP_OBJECTS = 4;
const MAX_OPTIONS = 4;
const MAX_OPTION_RECORDS = 10;
const MAX_FIELDS = 12;
const MAX_VALUE = 255;

const kinds: readonly GuidedStepKind[] = ['pick_or_create', 'place', 'fields', 'optional_record', 'review'];
const isText = (value: unknown, max = 200): value is string => typeof value === 'string' && value.length > 0 && value.length <= max;
const isName = (value: unknown): value is string => typeof value === 'string' && /^[a-z][a-z0-9_]{0,63}$/.test(value);
/** An object or field API name: `name`, or `plugin:name`. */
const isApiName = (value: unknown): value is string => isText(value, 200) && /^[A-Za-z0-9_.:-]+$/.test(value);
const isObject = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);

/** A list of API names, or `undefined` when any entry is not one or there are too many. */
function apiNames(value: unknown, max: number): string[] | undefined {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.length > max || !value.every(isApiName)) return undefined;
  return [...new Set(value)];
}

function setFromApi(value: unknown): GuidedSet | undefined {
  if (!isObject(value) || !isApiName(value.field) || !isName(value.step) || !isName(value.part)) return undefined;
  const fromFields: Record<string, string> = {};
  if (value.from_fields !== undefined) {
    if (!isObject(value.from_fields)) return undefined;
    for (const [object, field] of Object.entries(value.from_fields)) {
      if (!isApiName(object) || !isApiName(field)) return undefined;
      fromFields[object] = field;
    }
  }
  return {field: value.field, step: value.step, part: value.part, fromFields};
}

function recordFromApi(value: unknown): GuidedCreateRecord | undefined {
  if (!isObject(value) || !isName(value.name) || !isApiName(value.object)) return undefined;
  const fields = apiNames(value.fields, MAX_FIELDS);
  if (!fields) return undefined;
  const values: Record<string, string> = {};
  if (value.values !== undefined) {
    if (!isObject(value.values)) return undefined;
    for (const [field, literal] of Object.entries(value.values)) {
      if (!isApiName(field) || typeof literal !== 'string' || literal.length > MAX_VALUE) return undefined;
      values[field] = literal;
    }
  }
  return {name: value.name, object: value.object, fields, values};
}

function optionFromApi(value: unknown): GuidedCreateOption | undefined {
  if (!isObject(value) || !isName(value.name) || !isText(value.label) || !Array.isArray(value.records)) return undefined;
  if (value.records.length === 0 || value.records.length > MAX_OPTION_RECORDS) return undefined;
  const records = value.records.map(recordFromApi);
  if (records.some(record => record === undefined)) return undefined;
  const made = records as GuidedCreateRecord[];
  if (new Set(made.map(record => record.name)).size !== made.length) return undefined;
  // A reference names a record made earlier in the same option.
  for (const [index, record] of made.entries()) {
    for (const literal of Object.values(record.values)) {
      if (!literal.startsWith('@{')) continue;
      const source = optionReference(literal);
      if (!source || !made.slice(0, index).some(earlier => earlier.name === source)) return undefined;
    }
  }
  return {name: value.name, label: value.label, records: made};
}

function stepFromApi(value: unknown): GuidedStep | undefined {
  if (!isObject(value) || !isName(value.name) || !isText(value.title)) return undefined;
  const kind = kinds.find(known => known === value.kind);
  if (!kind) return undefined;
  const objects = apiNames(value.objects, MAX_STEP_OBJECTS);
  const fields = apiNames(value.fields, MAX_FIELDS);
  if (!objects || !fields) return undefined;
  if (value.object !== undefined && !isApiName(value.object)) return undefined;
  if (value.address_field !== undefined && !isApiName(value.address_field)) return undefined;
  if (value.main_field !== undefined && (kind !== 'optional_record' || !isApiName(value.main_field))) return undefined;
  const options = value.create_options === undefined ? [] : value.create_options;
  const sets = value.sets === undefined ? [] : value.sets;
  if (!Array.isArray(options) || options.length > MAX_OPTIONS || !Array.isArray(sets) || sets.length > MAX_FIELDS) return undefined;
  const createOptions = options.map(optionFromApi);
  const resolvedSets = sets.map(setFromApi);
  if (createOptions.some(option => option === undefined) || resolvedSets.some(set => set === undefined)) return undefined;
  const step: GuidedStep = {
    name: value.name,
    kind,
    title: value.title,
    objects,
    ...(typeof value.object === 'string' ? {object: value.object} : {}),
    ...(typeof value.address_field === 'string' ? {addressField: value.address_field} : {}),
    ...(typeof value.main_field === 'string' ? {mainField: value.main_field} : {}),
    canCreate: value.can_create === true,
    fields,
    createOptions: createOptions as GuidedCreateOption[],
    sets: resolvedSets as GuidedSet[],
    fallback: value.fallback === true,
  };
  // Each kind carries what it needs to run.
  if (kind === 'pick_or_create' && step.objects.length === 0 && step.createOptions.length === 0) return undefined;
  if (kind === 'place' && (!step.object || !step.addressField)) return undefined;
  if (kind === 'fields' && step.fields.length === 0) return undefined;
  if (kind === 'optional_record' && !step.object) return undefined;
  return step;
}

function guidedCreateFromApi(value: unknown): GuidedCreate | undefined {
  if (!isObject(value) || !isText(value.id) || !isText(value.plugin) || !isText(value.label) || !isApiName(value.object) || !Array.isArray(value.steps)) return undefined;
  if (value.steps.length === 0 || value.steps.length > MAX_STEPS) return undefined;
  const parsed = value.steps.map(stepFromApi);
  // A step the shell cannot read would leave records unmade or unlinked: the whole guided create is dropped and New opens the full form.
  if (parsed.some(step => step === undefined)) return undefined;
  const steps = parsed as GuidedStep[];
  if (new Set(steps.map(step => step.name)).size !== steps.length) return undefined;
  const asking = steps.filter(step => step.kind !== 'review');
  if (asking.length === 0) return undefined;
  // A set names the step itself or an earlier one.
  for (const [index, step] of steps.entries()) {
    if (step.sets.some(set => !steps.slice(0, index + 1).some(earlier => earlier.name === set.step))) return undefined;
  }
  // The review is always last, and added when the plugin did not declare one (§2).
  const review = steps.find(step => step.kind === 'review') ?? {name: 'review', kind: 'review' as const, title: '', objects: [], canCreate: false, fields: [], createOptions: [], sets: [], fallback: false};
  if (asking.some(step => step.name === review.name)) return undefined;
  return {id: value.id, plugin: value.plugin, label: value.label, object: value.object, steps: [...asking, review]};
}

/**
 * The guided creates a contribution response carries (ADR 0046 §8), as
 * inert data: one of an unexpected shape, or a second for the same id, is
 * dropped, so New opens the full form instead.
 */
export function guidedCreatesFromApi(value: unknown): GuidedCreate[] {
  if (!Array.isArray(value)) return [];
  const guided: GuidedCreate[] = [];
  for (const entry of value.slice(0, MAX_GUIDED_CREATES)) {
    const parsed = guidedCreateFromApi(entry);
    if (parsed && !guided.some(known => known.id === parsed.id)) guided.push(parsed);
  }
  return guided;
}

/** The guided create New offers for an object: the first one served for it. */
export function guidedCreateFor(guided: readonly GuidedCreate[], object: string): GuidedCreate | undefined {
  return guided.find(entry => entry.object === object);
}

/** The record an option's `@{record.id}` names, or `undefined`. */
function optionReference(literal: string): string | undefined {
  return /^@\{([a-z][a-z0-9_]*)\.id\}$/.exec(literal)?.[1];
}

/** A record the member picked in a step. */
export type PickedRecord = {object: string; id: string; name: string; values: Record<string, unknown>};

/** What the member answered in one step, with values already as the API takes them. */
export type StepAnswer =
  | {kind: 'pick'; record: PickedRecord}
  /** A create option, with what the member typed per record. */
  | {kind: 'create'; option: string; values: Record<string, Record<string, unknown>>}
  /** A new record a `place` or `optional_record` step makes. */
  | {kind: 'new'; values: Record<string, unknown>}
  | {kind: 'skip'};

export type CompositeCreate = {method: 'create'; reference: string; object: string; values: Record<string, unknown>};

/** The composite a finished guided create sends, and which step owns each operation. */
export type GuidedComposite = {operations: CompositeCreate[]; owners: Record<string, string>; main: string};

/** The reference of the main record's operation. */
export const MAIN_REFERENCE = 'main';

/**
 * The composite of a finished guided create (ADR 0046 §6): the records
 * of each create option, new place and optional record, in step order,
 * then the main record with its fields and every step's `sets`, so a set
 * can always name a record made before it; last, the optional records
 * that point at the main record through their `mainField`. `literal`
 * turns a create option's fixed value into the field's API value.
 */
export function guidedComposite(guided: GuidedCreate, answers: Readonly<Record<string, StepAnswer>>, mainValues: Readonly<Record<string, unknown>>, literal: (object: string, field: string, value: string) => unknown = (_object, _field, value) => value): GuidedComposite {
  const operations: CompositeCreate[] = [];
  const owners: Record<string, string> = {};
  // The references of what each step made, by record name (a place or optional record is named by its step).
  const made: Record<string, Record<string, string>> = {};
  const add = (step: string, object: string, values: Record<string, unknown>): string => {
    const reference = `r${operations.length + 1}`;
    operations.push({method: 'create', reference, object, values});
    owners[reference] = step;
    return reference;
  };

  // Optional records made after the main record, pointing at it.
  const after: {step: string; object: string; values: Record<string, unknown>}[] = [];
  for (const step of guided.steps) {
    const answer = answers[step.name];
    if (step.kind === 'optional_record' && step.mainField && answer?.kind === 'new' && step.object) {
      after.push({step: step.name, object: step.object, values: {...answer.values, [step.mainField]: `@{${MAIN_REFERENCE}.id}`}});
      continue;
    }
    if (step.kind === 'pick_or_create' && answer?.kind === 'create') {
      const option = step.createOptions.find(entry => entry.name === answer.option);
      if (!option) continue;
      const references: Record<string, string> = {};
      for (const record of option.records) {
        const values: Record<string, unknown> = {};
        // Only the fields the option asks for are taken from what the member typed, and the
        // record's name, which the wizard asks for when the engine does not compose it.
        const typed = answer.values[record.name] ?? {};
        for (const field of [...record.fields, 'name']) if (Object.prototype.hasOwnProperty.call(typed, field)) values[field] = typed[field];
        for (const [field, value] of Object.entries(record.values)) {
          const source = optionReference(value);
          values[field] = source ? `@{${references[source]}.id}` : literal(record.object, field, value);
        }
        references[record.name] = add(step.name, record.object, values);
      }
      made[step.name] = references;
    } else if (step.kind === 'place' && answer?.kind === 'new' && step.canCreate && step.object) {
      made[step.name] = {[step.name]: add(step.name, step.object, answer.values)};
    } else if (step.kind === 'optional_record' && answer?.kind === 'new' && step.object) {
      made[step.name] = {[step.name]: add(step.name, step.object, answer.values)};
    }
  }

  const sets: Record<string, unknown> = {};
  for (const step of guided.steps) {
    for (const set of step.sets) {
      const value = setValue(set, answers[set.step], made[set.step], operations);
      if (value !== undefined) sets[set.field] = value;
    }
  }
  operations.push({method: 'create', reference: MAIN_REFERENCE, object: guided.object, values: {...mainValues, ...sets}});
  owners[MAIN_REFERENCE] = '';
  for (const record of after) add(record.step, record.object, record.values);
  return {operations, owners, main: MAIN_REFERENCE};
}

/** The value one `sets` entry gives the main record, or `undefined` when its step gave none. */
function setValue(set: GuidedSet, answer: StepAnswer | undefined, made: Record<string, string> | undefined, operations: readonly CompositeCreate[]): unknown {
  if (answer?.kind === 'pick') {
    // The part names the picked record itself: its id, or its object (`@{customer.account}` on an account).
    if (set.part === 'id' || localName(answer.record.object) === set.part) return answer.record.id;
    const field = set.fromFields[answer.record.object];
    const value = field ? answer.record.values[field] : undefined;
    return typeof value === 'string' && value ? value : undefined;
  }
  if (!made) return undefined;
  const references = Object.values(made);
  if (set.part === 'id') return references[0] ? `@{${references[0]}.id}` : undefined;
  // A record the step's create option makes, by its name.
  const named = made[set.part];
  if (named) return `@{${named}.id}`;
  // A field of a record the step made: the value it was made with, such as a reference to another of its records.
  for (const reference of references) {
    const operation = operations.find(entry => entry.reference === reference);
    const field = operation ? set.fromFields[operation.object] : undefined;
    const value = field && operation ? operation.values[field] : undefined;
    if (typeof value === 'string' && value) return value;
  }
  return undefined;
}

/** An object's name without its plugin. */
function localName(apiName: string): string {
  const colon = apiName.indexOf(':');
  return colon < 0 ? apiName : apiName.slice(colon + 1);
}

/** Composite result codes that only say another operation failed. */
const KNOCK_ON = new Set(['composite.rolled_back', 'composite.not_run']);

/** Whether a failed result is the cause, rather than an operation rolled back or not run because of another. */
export function isCause(code: string): boolean {
  return !KNOCK_ON.has(code);
}
