import {holdsReference, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectsClient} from './api';
import {fieldAccess, type Dropped} from '../drafts/model';
import type {DraftInput, GuidedDraft, GuidedDraftStep} from '../drafts/types';
import type {GuidedCreate, GuidedStep, PickedRecord} from './guided';

/**
 * A guided create's draft (ADR 0046 §1, ADR 0036): what each step was
 * answered with, read back as inert data and re-checked against the guided
 * create, the objects and the member's access as they are now. Nothing in
 * it is trusted but the member's own input; picked records are read again.
 */

/** A step's answer, restored as the wizard holds it. */
export type RestoredStep =
  | {mode: 'pick'; record: PickedRecord}
  | {mode: 'create'; option: string; drafts: Record<string, Record<string, DraftInput>>}
  | {mode: 'new'; draft: Record<string, DraftInput>};

export type RestoredGuided = {
  /** The step to open on. */
  index: number;
  states: Record<string, RestoredStep>;
  names: Record<string, string>;
  countries: string[];
  areas: NonNullable<GuidedDraft['areas']>;
  dropped: Dropped;
};

/** Bounds on what a draft may hold; anything larger is not a draft this shell wrote. */
const MAX_STEPS = 8;
const MAX_RECORDS = 10;
const MAX_FIELDS = 64;
const MAX_TEXT = 100_000;
const MAX_LIST = 1_000;

const isRecord = (value: unknown): value is Record<string, unknown> => value !== null && typeof value === 'object' && !Array.isArray(value);
const isText = (value: unknown, max = MAX_TEXT): value is string => typeof value === 'string' && value.length <= max;

function isInput(value: unknown): value is DraftInput {
  if (typeof value === 'boolean') return true;
  if (isText(value)) return true;
  return Array.isArray(value) && value.length <= MAX_LIST && value.every(item => isText(item));
}

function readValues(value: unknown): Record<string, DraftInput> | null {
  if (!isRecord(value)) return null;
  const entries = Object.entries(value);
  if (entries.length > MAX_FIELDS) return null;
  const values: Record<string, DraftInput> = {};
  for (const [field, input] of entries) {
    if (!isText(field, 200) || !isInput(input)) return null;
    values[field] = input;
  }
  return values;
}

function readStep(value: unknown): GuidedDraftStep | null {
  if (!isRecord(value)) return null;
  if (value.mode === 'pick') {
    const record = value.record;
    if (!isRecord(record) || !isText(record.object, 200) || !isText(record.id, 200) || !isText(record.name, 1_000)) return null;
    return {mode: 'pick', record: {object: record.object, id: record.id, name: record.name}};
  }
  if (value.mode === 'create') {
    if (!isText(value.option, 200) || !isRecord(value.records)) return null;
    const entries = Object.entries(value.records);
    if (entries.length > MAX_RECORDS) return null;
    const records: Record<string, Record<string, DraftInput>> = {};
    for (const [name, values] of entries) {
      const read = readValues(values);
      if (!isText(name, 200) || !read) return null;
      records[name] = read;
    }
    return {mode: 'create', option: value.option, records};
  }
  if (value.mode === 'new') {
    const values = readValues(value.values);
    return values ? {mode: 'new', values} : null;
  }
  return null;
}

/** What is known of the second lines. Without it a line is the member's, so what does not read is left out and never refuses the draft. */
function readAreas(value: unknown): NonNullable<GuidedDraft['areas']> {
  const entries = isRecord(value) ? Object.entries(value) : [];
  if (entries.length > MAX_FIELDS) return {};
  return Object.fromEntries(entries.flatMap(([key, line]) => isText(key, 500) && isRecord(line) && isText(line.area, 200) && isText(line.place, 1_000) && isText(line.emptied, 1_000)
    ? [[key, {area: line.area, place: line.place, emptied: line.emptied}]] : []));
}

/** Reads a draft's guided part, or `null` when it is missing or malformed. */
export function readGuidedDraft(value: unknown): GuidedDraft | null {
  if (!isRecord(value) || !isText(value.id, 200) || !isText(value.step, 200)) return null;
  if (!isRecord(value.steps) || !isRecord(value.names) || !Array.isArray(value.countries)) return null;
  const stepEntries = Object.entries(value.steps);
  if (stepEntries.length > MAX_STEPS) return null;
  const steps: Record<string, GuidedDraftStep> = {};
  for (const [name, step] of stepEntries) {
    const read = readStep(step);
    if (!isText(name, 200) || !read) return null;
    steps[name] = read;
  }
  const names: Record<string, string> = {};
  const nameEntries = Object.entries(value.names);
  if (nameEntries.length > MAX_FIELDS * MAX_RECORDS) return null;
  for (const [key, name] of nameEntries) {
    if (!isText(key, 500) || !isText(name, 1_000)) return null;
    names[key] = name;
  }
  if (value.countries.length > MAX_FIELDS || !value.countries.every(key => isText(key, 500))) return null;
  const areas = readAreas(value.areas);
  return {id: value.id, step: value.step, steps, names, countries: value.countries as string[], ...(Object.keys(areas).length > 0 && {areas})};
}

/** Whether a typed value still fits a field as it is now. */
function fits(field: ObjectField, value: DraftInput): boolean {
  if (field.type === 'boolean') return typeof value === 'boolean';
  if (field.type === 'multi_picklist') return Array.isArray(value) && value.every(item => field.options.some(option => option.value === item));
  if (field.type === 'text_list' || field.type === 'address') return Array.isArray(value);
  if (typeof value !== 'string') return false;
  if (field.type === 'picklist') return value === '' || field.options.some(option => option.value === value);
  return true;
}

function unavailable(error: unknown): boolean {
  return error instanceof ObjectsApiError && (error.reason === 'missing' || error.reason === 'denied');
}

/**
 * Keeps the values of fields the step still asks, that the member may
 * still change, and that still fit; a chosen record must still be
 * readable. Others are dropped: named when the member could see the field.
 */
async function keepValues(client: ObjectsClient, object: ObjectDescription | undefined, asked: readonly string[], values: Record<string, DraftInput>, dropped: Dropped): Promise<Record<string, DraftInput>> {
  const kept: Record<string, DraftInput> = {};
  for (const [api, value] of Object.entries(values)) {
    if (api === 'name') {
      if (asked.includes('name') && typeof value === 'string') kept.name = value;
      else dropped.unnamed += 1;
      continue;
    }
    const field = object?.fields.find(item => item.apiName === api);
    if (!field || !fieldAccess(field).read) { dropped.unnamed += 1; continue; }
    if (!asked.includes(api) || !fieldAccess(field).write || !fits(field, value)) { dropped.named.push(field.label); continue; }
    if (holdsReference(field.type) && typeof value === 'string' && value && field.type !== 'related_to' && field.referenceObject) {
      try {
        await client.getRecord(field.referenceObject, value);
      } catch (error) {
        if (unavailable(error)) { dropped.named.push(field.label); continue; }
        throw error;
      }
    } else if (field.type === 'related_to' && typeof value === 'string' && value) {
      // The chosen object is not kept for a step's records; the member chooses again.
      dropped.named.push(field.label);
      continue;
    }
    kept[api] = value;
  }
  return kept;
}

/**
 * Restores a guided create's steps from a draft (ADR 0036 §5): a step that
 * is gone, an option no longer offered or a record the member can no longer
 * read is dropped and named by its step; values are kept only where the
 * step still asks them. Errors other than "not available" propagate, so a
 * network failure never loses a draft.
 */
export async function restoreGuidedSteps({client, guided, described, saved, asked}: {
  client: ObjectsClient;
  guided: GuidedCreate;
  described: Record<string, ObjectDescription>;
  saved: GuidedDraft;
  /** The fields a step asks: for a record of one of its create options, or for its new record. */
  asked: (step: GuidedStep, option?: string, record?: string) => string[];
}): Promise<RestoredGuided> {
  const dropped: Dropped = {named: [], unnamed: 0};
  const states: Record<string, RestoredStep> = {};
  const keys = new Set<string>();
  for (const [name, answer] of Object.entries(saved.steps)) {
    const step = guided.steps.find(entry => entry.name === name);
    if (!step || step.kind === 'fields' || step.kind === 'review') { dropped.unnamed += 1; continue; }
    if (answer.mode === 'pick') {
      const allowed = step.kind === 'pick_or_create' ? step.objects : step.kind === 'place' && step.object ? [step.object] : [];
      if (!allowed.includes(answer.record.object) || !described[answer.record.object]?.access.read) { dropped.named.push(step.title); continue; }
      try {
        const record = await client.getRecord(answer.record.object, answer.record.id);
        if (record.isDeleted) { dropped.named.push(step.title); continue; }
        states[name] = {mode: 'pick', record: {object: answer.record.object, id: record.id, name: record.name, values: record.values}};
      } catch (error) {
        if (unavailable(error)) { dropped.named.push(step.title); continue; }
        throw error;
      }
    } else if (answer.mode === 'create') {
      const option = step.kind === 'pick_or_create' ? step.createOptions.find(entry => entry.name === answer.option) : undefined;
      if (!option) { dropped.named.push(step.title); continue; }
      const drafts: Record<string, Record<string, DraftInput>> = {};
      for (const record of option.records) {
        drafts[record.name] = await keepValues(client, described[record.object], asked(step, option.name, record.name), answer.records[record.name] ?? {}, dropped);
        for (const field of Object.keys(drafts[record.name] ?? {})) keys.add(`${record.object}:${record.name}.${field}`);
      }
      states[name] = {mode: 'create', option: option.name, drafts};
    } else {
      const usable = step.kind === 'place' ? step.canCreate : step.kind === 'optional_record';
      const object = step.object ? described[step.object] : undefined;
      if (!usable || !object) { dropped.named.push(step.title); continue; }
      const draft = await keepValues(client, object, asked(step), answer.values, dropped);
      for (const field of Object.keys(draft)) keys.add(`${object.apiName}:${field}`);
      states[name] = {mode: 'new', draft};
    }
  }
  const index = Math.max(guided.steps.findIndex(entry => entry.name === saved.step), 0);
  return {
    index,
    states,
    // Names and country choices are kept only for what was kept; the main record's are the caller's.
    names: Object.fromEntries(Object.entries(saved.names).filter(([key]) => keys.has(key) || key.startsWith(`${guided.object}:`))),
    countries: saved.countries,
    areas: saved.areas ?? {},
    dropped,
  };
}

/** A step's answer as a draft keeps it: picked records by id and name only. */
export function guidedDraftStep(state: RestoredStep): GuidedDraftStep {
  if (state.mode === 'pick') return {mode: 'pick', record: {object: state.record.object, id: state.record.id, name: state.record.name}};
  if (state.mode === 'create') return {mode: 'create', option: state.option, records: state.drafts};
  return {mode: 'new', values: state.draft};
}
