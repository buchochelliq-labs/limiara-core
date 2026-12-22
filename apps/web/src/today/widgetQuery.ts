// The widget builder's query (ADR 0048 §4). A widget keeps query-language
// text (ADR 0019); the builder writes that text from what the member picked
// and reads back only the text it writes, so a widget made with the builder
// reopens in it and any other text is shown as text. Nothing here runs a
// query: the server plans and runs it as the member every time.

import type {FieldType, ObjectDescription, ObjectField} from '../objects/api';

export type WidgetKind = 'count' | 'list' | 'next';

/** The relative periods the builder offers, as the language names them, in the workspace's time zone. */
export const PERIODS = [
  'TODAY', 'YESTERDAY', 'TOMORROW',
  'THIS_WEEK', 'LAST_WEEK', 'NEXT_WEEK',
  'THIS_MONTH', 'LAST_MONTH', 'NEXT_MONTH',
  'THIS_YEAR',
  'LAST_N_DAYS:7', 'LAST_N_DAYS:30', 'NEXT_N_DAYS:7', 'NEXT_N_DAYS:30',
] as const;
export type Period = typeof PERIODS[number];

/** The period a count compares with, for the period it counts. */
export const COMPARED_PERIODS: Partial<Record<Period, Period>> = {TODAY: 'YESTERDAY', THIS_WEEK: 'LAST_WEEK', THIS_MONTH: 'LAST_MONTH'};

export type NumberOp = 'eq' | 'ne' | 'lt' | 'le' | 'gt' | 'ge';

/** One condition, each a field, a comparison and a value (ADR 0048 §4). */
export type Condition =
  | {field: string; op: 'me' | 'not_me'}
  | {field: string; op: 'empty' | 'not_empty'}
  | {field: string; op: 'in' | 'not_in'; values: string[]}
  | {field: string; op: 'period' | 'before' | 'after'; period: Period}
  | {field: string; op: 'is' | 'is_not' | 'contains'; text: string}
  | {field: string; op: NumberOp; number: number}
  | {field: string; op: 'true' | 'false'};
export type ConditionOp = Condition['op'];

export type WidgetOrder = {field: string; descending: boolean};

/** What the member picked: the object, its conditions, and how the records are shown. */
export type WidgetModel = {
  kind: WidgetKind;
  object: string;
  conditions: Condition[];
  /** For a list or next: up to three fields shown beside each record's name. */
  fields: string[];
  /** For a list or next. */
  order: WidgetOrder | null;
  /** For a count: also count the period before the one it counts. */
  compare: boolean;
};

/** The most conditions the builder offers. */
export const MAX_CONDITIONS = 5;
/** The most fields a list or next shows beside the name (`MAX_CARD_FIELDS`). */
export const MAX_SHOWN_FIELDS = 3;

// --- What a field allows ----------------------------------------------------

/** Standard fields every object has, and their types, as the language names them. */
export const STANDARD_FIELDS = ['name', 'owner', 'created_by', 'updated_by', 'created_at', 'updated_at'] as const;
export type StandardField = typeof STANDARD_FIELDS[number];
const USER_FIELDS = new Set<string>(['owner', 'created_by', 'updated_by']);

/** How the builder treats a field: what it compares and what it may order by. */
export type FieldKind = 'user' | 'date' | 'text' | 'number' | 'picklist' | 'boolean' | 'lookup';

function customKind(type: FieldType): FieldKind | undefined {
  switch (type) {
    case 'date': case 'date_time': return 'date';
    case 'text': case 'email': case 'phone': case 'url': return 'text';
    case 'number': case 'currency': case 'percent': return 'number';
    case 'picklist': return 'picklist';
    case 'boolean': return 'boolean';
    case 'lookup': case 'master_detail': return 'lookup';
    default: return undefined;
  }
}

/** A field the builder can use, with what it allows. */
export type BuilderField = {
  apiName: string;
  /** The field's label, or `undefined` for a standard field, which the interface names. */
  label?: string;
  kind: FieldKind | undefined;
  /** It may be filtered and ordered by: standard fields, lookups and indexed fields only (ADR 0019). */
  filterable: boolean;
  options: {value: string; label: string}[];
};

const readable = (field: ObjectField) => field.access?.read !== false;

/** The fields of an object the builder offers, standard ones first. */
export function builderFields(object: ObjectDescription): BuilderField[] {
  const standard: BuilderField[] = STANDARD_FIELDS.map(apiName => ({
    apiName,
    kind: apiName === 'name' ? 'text' : USER_FIELDS.has(apiName) ? 'user' : 'date',
    filterable: true,
    options: [],
  }));
  const custom = object.fields
    .filter(field => readable(field) && !STANDARD_FIELDS.includes(field.apiName as StandardField))
    .map((field): BuilderField => {
      const kind = customKind(field.type);
      const formula = field.type === 'formula' || field.type === 'rollup';
      return {
        apiName: field.apiName,
        label: field.label,
        kind,
        filterable: !formula && kind !== undefined && (kind === 'lookup' || field.indexed),
        options: field.options.filter(option => option.active).map(option => ({value: option.value, label: option.label})),
      };
    });
  return [...standard, ...custom];
}

/** The comparisons a field of this kind offers, in order. */
export function operatorsFor(kind: FieldKind | undefined): ConditionOp[] {
  switch (kind) {
    case 'user': return ['me', 'not_me', 'empty', 'not_empty'];
    case 'date': return ['period', 'before', 'after', 'empty', 'not_empty'];
    case 'text': return ['is', 'is_not', 'contains', 'empty', 'not_empty'];
    case 'number': return ['eq', 'ne', 'lt', 'le', 'gt', 'ge', 'empty', 'not_empty'];
    case 'picklist': return ['in', 'not_in', 'empty', 'not_empty'];
    case 'boolean': return ['true', 'false'];
    case 'lookup': return ['empty', 'not_empty'];
    default: return [];
  }
}

/** A new condition on a field, with the field's first comparison and an empty value. */
export function newCondition(field: BuilderField): Condition | undefined {
  const op = operatorsFor(field.kind)[0];
  return op ? conditionWithOp(field.apiName, op) : undefined;
}

/** A condition on `field` with comparison `op`, keeping a value of the same shape from `previous`. */
export function conditionWithOp(field: string, op: ConditionOp, previous?: Condition): Condition {
  switch (op) {
    case 'me': case 'not_me': case 'empty': case 'not_empty': case 'true': case 'false':
      return {field, op};
    case 'in': case 'not_in':
      return {field, op, values: previous && 'values' in previous ? previous.values : []};
    case 'period': case 'before': case 'after':
      return {field, op, period: previous && 'period' in previous ? previous.period : 'TODAY'};
    case 'is': case 'is_not': case 'contains':
      return {field, op, text: previous && 'text' in previous ? previous.text : ''};
    default:
      return {field, op, number: previous && 'number' in previous ? previous.number : 0};
  }
}

/** Whether a condition fits its field: the field is offered, filterable, and allows the comparison. */
export function conditionFits(condition: Condition, fields: readonly BuilderField[]): boolean {
  const field = fields.find(candidate => candidate.apiName === condition.field);
  if (!field?.filterable || !operatorsFor(field.kind).includes(condition.op)) return false;
  if ('values' in condition) return condition.values.length > 0 && condition.values.every(value => field.options.some(option => option.value === value));
  if ('text' in condition) return condition.text.length > 0;
  if ('number' in condition) return Number.isFinite(condition.number);
  return true;
}

/** Whether the whole model fits the object's fields, so the builder can show it. */
export function modelFits(model: WidgetModel, fields: readonly BuilderField[]): boolean {
  const known = (apiName: string) => fields.some(field => field.apiName === apiName);
  if (!model.conditions.every(condition => conditionFits(condition, fields))) return false;
  if (!model.fields.every(known) || model.fields.includes('name')) return false;
  if (model.order && !fields.some(field => field.apiName === model.order?.field && field.filterable)) return false;
  return true;
}

// --- Writing ------------------------------------------------------------------

/** A text literal, with the language's escapes. */
export function textLiteral(value: string): string {
  return `'${value.replace(/[\\']/g, match => `\\${match}`).replace(/\n/g, '\\n').replace(/\t/g, '\\t').replace(/\r/g, '\\r')}'`;
}

/** A LIKE pattern finding `value` anywhere: its own `%` and `_` are not wildcards. */
function containsLiteral(value: string): string {
  const escaped = value.replace(/[\\']/g, match => `\\${match}`).replace(/[%_]/g, match => `\\${match}`)
    .replace(/\n/g, '\\n').replace(/\t/g, '\\t').replace(/\r/g, '\\r');
  return `'%${escaped}%'`;
}

const numberSymbols: Record<NumberOp, string> = {eq: '=', ne: '!=', lt: '<', le: '<=', gt: '>', ge: '>='};

function writeNumber(value: number): string {
  // Plain decimal notation: the language reads no exponents.
  if (Number.isInteger(value)) return value.toFixed(0);
  return value.toFixed(10).replace(/0+$/, '').replace(/\.$/, '');
}

export function writeCondition(condition: Condition): string {
  const {field} = condition;
  switch (condition.op) {
    case 'me': return `${field} = $me`;
    case 'not_me': return `${field} != $me`;
    case 'empty': return `${field} = null`;
    case 'not_empty': return `${field} != null`;
    case 'in': return `${field} IN (${condition.values.map(textLiteral).join(', ')})`;
    case 'not_in': return `${field} NOT IN (${condition.values.map(textLiteral).join(', ')})`;
    case 'period': return `${field} = ${condition.period}`;
    case 'before': return `${field} < ${condition.period}`;
    case 'after': return `${field} > ${condition.period}`;
    case 'is': return `${field} = ${textLiteral(condition.text)}`;
    case 'is_not': return `${field} != ${textLiteral(condition.text)}`;
    case 'contains': return `${field} LIKE ${containsLiteral(condition.text)}`;
    case 'true': return `${field} = true`;
    case 'false': return `${field} = false`;
    default: return `${field} ${numberSymbols[condition.op]} ${writeNumber(condition.number)}`;
  }
}

function whereClause(conditions: readonly Condition[]): string {
  return conditions.length === 0 ? '' : ` WHERE ${conditions.map(writeCondition).join(' AND ')}`;
}

/** The query text the widget keeps. */
export function writeQuery(model: WidgetModel): string {
  if (model.kind === 'count') return `SELECT COUNT() FROM ${model.object}${whereClause(model.conditions)}`;
  const selected = ['name', ...model.fields].join(', ');
  const order = model.order ? ` ORDER BY ${model.order.field}${model.order.descending ? ' DESC' : ''}` : '';
  return `SELECT ${selected} FROM ${model.object}${whereClause(model.conditions)}${order}`;
}

/** The condition a count's comparison changes: the first counting today, this week or this month. */
export function comparedCondition(model: Pick<WidgetModel, 'conditions'>): number {
  return model.conditions.findIndex(condition => condition.op === 'period' && COMPARED_PERIODS[condition.period] !== undefined);
}

/** The period a count is compared with, when it can be. */
export function comparedPeriod(model: Pick<WidgetModel, 'conditions'>): Period | undefined {
  const index = comparedCondition(model);
  const condition = model.conditions[index];
  return condition && condition.op === 'period' ? COMPARED_PERIODS[condition.period] : undefined;
}

/** The comparison's query: the same count over the period before. */
export function writeCompareQuery(model: WidgetModel): string | undefined {
  if (model.kind !== 'count' || !model.compare) return undefined;
  const index = comparedCondition(model);
  const condition = model.conditions[index];
  if (!condition || condition.op !== 'period') return undefined;
  const before = COMPARED_PERIODS[condition.period];
  if (!before) return undefined;
  const conditions = model.conditions.map((item, at) => (at === index ? {...condition, period: before} : item));
  return writeQuery({...model, conditions});
}

// --- Reading back -------------------------------------------------------------

type Token =
  | {kind: 'word'; text: string}
  | {kind: 'text'; value: string; contains?: string}
  | {kind: 'number'; value: number}
  | {kind: 'symbol'; text: string};

const WORD = /[A-Za-z_$][A-Za-z0-9_.:$-]*/y;
const NUMBER = /-?\d+(?:\.\d+)?/y;
const SYMBOL = /!=|<=|>=|[=<>(),]/y;

function readText(source: string, start: number): {end: number; value: string; contains?: string} | undefined {
  let at = start + 1;
  let value = '';
  let raw = '';
  while (at < source.length) {
    const char = source[at] ?? '';
    at += 1;
    if (char === '\'') {
      // A LIKE pattern the builder writes: %text%, with its own % and _ escaped.
      const contains = /^%((?:[^%_\\]|\\.)*)%$/s.test(raw) ? value.slice(1, -1) : undefined;
      return {end: at, value, ...(contains !== undefined ? {contains} : {})};
    }
    if (char === '\\') {
      const escaped = source[at];
      at += 1;
      const resolved = escaped === 'n' ? '\n' : escaped === 't' ? '\t' : escaped === 'r' ? '\r' : escaped === '\'' || escaped === '\\' || escaped === '%' || escaped === '_' ? escaped : undefined;
      if (resolved === undefined) return undefined;
      value += resolved;
      raw += `\\${escaped}`;
    } else {
      value += char;
      raw += char;
    }
  }
  return undefined;
}

function tokenize(source: string): Token[] | undefined {
  const tokens: Token[] = [];
  let at = 0;
  const scanners = [
    [NUMBER, (text: string): Token => ({kind: 'number', value: Number(text)})],
    [WORD, (text: string): Token => ({kind: 'word', text})],
    [SYMBOL, (text: string): Token => ({kind: 'symbol', text})],
  ] as const;
  while (at < source.length) {
    const char = source[at] ?? '';
    if (/\s/.test(char)) { at += 1; continue; }
    if (char === '\'') {
      const text = readText(source, at);
      if (!text) return undefined;
      tokens.push({kind: 'text', value: text.value, ...(text.contains !== undefined ? {contains: text.contains} : {})});
      at = text.end;
      continue;
    }
    const before = at;
    for (const [pattern, make] of scanners) {
      pattern.lastIndex = at;
      const match = pattern.exec(source);
      if (match) { tokens.push(make(match[0])); at = pattern.lastIndex; break; }
    }
    // Nothing the builder writes starts here.
    if (at === before) return undefined;
  }
  return tokens;
}

class Reader {
  private at = 0;
  constructor(private readonly tokens: Token[]) {}
  peek(): Token | undefined { return this.tokens[this.at]; }
  done(): boolean { return this.at >= this.tokens.length; }
  next(): Token | undefined { const token = this.tokens[this.at]; this.at += 1; return token; }
  keyword(word: string): boolean {
    const token = this.peek();
    if (token?.kind === 'word' && token.text.toUpperCase() === word) { this.at += 1; return true; }
    return false;
  }
  symbol(text: string): boolean {
    const token = this.peek();
    if (token?.kind === 'symbol' && token.text === text) { this.at += 1; return true; }
    return false;
  }
  name(): string | undefined {
    const token = this.peek();
    if (token?.kind !== 'word' || token.text.startsWith('$') || RESERVED.has(token.text.toUpperCase())) return undefined;
    this.at += 1;
    return token.text;
  }
}

const RESERVED = new Set(['SELECT', 'FROM', 'WHERE', 'AND', 'OR', 'NOT', 'IN', 'LIKE', 'ORDER', 'BY', 'ASC', 'DESC', 'NULL', 'TRUE', 'FALSE', 'COUNT', 'LIMIT', 'GROUP']);
const periodSet = new Set<string>(PERIODS);
const symbolOps: Record<string, NumberOp> = {'=': 'eq', '!=': 'ne', '<': 'lt', '<=': 'le', '>': 'gt', '>=': 'ge'};

function readCondition(reader: Reader): Condition | undefined {
  const field = reader.name();
  if (!field) return undefined;
  if (reader.keyword('NOT')) {
    if (!reader.keyword('IN')) return undefined;
    const values = readList(reader);
    return values ? {field, op: 'not_in', values} : undefined;
  }
  if (reader.keyword('IN')) {
    const values = readList(reader);
    return values ? {field, op: 'in', values} : undefined;
  }
  if (reader.keyword('LIKE')) {
    const token = reader.next();
    return token?.kind === 'text' && token.contains !== undefined && token.contains.length > 0 ? {field, op: 'contains', text: token.contains} : undefined;
  }
  const symbol = reader.next();
  if (symbol?.kind !== 'symbol' || !(symbol.text in symbolOps)) return undefined;
  const op = symbol.text;
  const value = reader.next();
  if (!value) return undefined;
  if (value.kind === 'number') return {field, op: symbolOps[op] ?? 'eq', number: value.value};
  if (value.kind === 'text') {
    if (op === '=') return {field, op: 'is', text: value.value};
    if (op === '!=') return {field, op: 'is_not', text: value.value};
    return undefined;
  }
  if (value.kind !== 'word') return undefined;
  const word = value.text.toUpperCase();
  if (value.text === '$me') return op === '=' ? {field, op: 'me'} : op === '!=' ? {field, op: 'not_me'} : undefined;
  if (word === 'NULL') return op === '=' ? {field, op: 'empty'} : op === '!=' ? {field, op: 'not_empty'} : undefined;
  if (word === 'TRUE' || word === 'FALSE') return op === '=' ? {field, op: word === 'TRUE' ? 'true' : 'false'} : undefined;
  if (periodSet.has(value.text)) {
    const period = value.text as Period;
    if (op === '=') return {field, op: 'period', period};
    if (op === '<') return {field, op: 'before', period};
    if (op === '>') return {field, op: 'after', period};
  }
  return undefined;
}

function readList(reader: Reader): string[] | undefined {
  if (!reader.symbol('(')) return undefined;
  const values: string[] = [];
  for (;;) {
    const token = reader.next();
    if (token?.kind !== 'text') return undefined;
    values.push(token.value);
    if (reader.symbol(')')) return values;
    if (!reader.symbol(',')) return undefined;
  }
}

/**
 * Reads back a widget the builder wrote: its query, its fields and its
 * comparison. Any other text is `undefined`, and is shown as text.
 */
export function readWidget(kind: WidgetKind, query: string, fields: readonly string[], compareQuery?: string | null): WidgetModel | undefined {
  const tokens = tokenize(query);
  if (!tokens) return undefined;
  const reader = new Reader(tokens);
  if (!reader.keyword('SELECT')) return undefined;
  let selected: string[] = [];
  if (kind === 'count') {
    if (!reader.keyword('COUNT') || !reader.symbol('(') || !reader.symbol(')')) return undefined;
  } else {
    for (;;) {
      const name = reader.name();
      if (!name) return undefined;
      selected.push(name);
      if (!reader.symbol(',')) break;
    }
    if (selected[0] !== 'name') return undefined;
    selected = selected.slice(1);
  }
  if (!reader.keyword('FROM')) return undefined;
  const object = reader.name();
  if (!object) return undefined;
  const conditions: Condition[] = [];
  if (reader.keyword('WHERE')) {
    do {
      const condition = readCondition(reader);
      if (!condition) return undefined;
      conditions.push(condition);
    } while (reader.keyword('AND'));
  }
  let order: WidgetOrder | null = null;
  if (kind !== 'count' && reader.keyword('ORDER')) {
    if (!reader.keyword('BY')) return undefined;
    const field = reader.name();
    if (!field) return undefined;
    order = {field, descending: reader.keyword('DESC')};
  }
  if (!reader.done()) return undefined;
  if (kind !== 'count' && (selected.length !== fields.length || selected.some((field, index) => fields[index] !== field))) return undefined;
  if (kind === 'count' && fields.length > 0) return undefined;
  const model: WidgetModel = {kind, object, conditions, fields: kind === 'count' ? [] : selected, order, compare: false};
  // The builder writes the text again; anything it would write differently is not its own.
  if (writeQuery(model) !== query) return undefined;
  if (compareQuery) {
    const compared = {...model, compare: true};
    if (writeCompareQuery(compared) !== compareQuery) return undefined;
    return compared;
  }
  return model;
}
