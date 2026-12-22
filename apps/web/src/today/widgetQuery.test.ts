import {describe, expect, it} from 'vitest';
import type {ObjectDescription, ObjectField} from '../objects/api';
import {builderFields, conditionFits, modelFits, operatorsFor, readWidget, textLiteral, writeCompareQuery, writeQuery, type WidgetModel} from './widgetQuery';

const job = 'platform.fieldservice:job';

function field(apiName: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label: apiName, description: null, type, origin: 'plugin', required: false, unique: false, indexed: true, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

const object = {
  apiName: job, label: 'Job', pluralLabel: 'Jobs', fields: [
    field('platform.fieldservice:status', 'picklist', {options: [{value: 'unscheduled', label: 'Unscheduled', active: true}, {value: 'done', label: 'Done', active: true}, {value: 'old', label: 'Old', active: false}] as ObjectField['options']}),
    field('platform.fieldservice:due', 'date'),
    field('platform.fieldservice:client_name', 'text'),
    field('platform.fieldservice:notes', 'long_text', {indexed: false}),
    field('platform.fieldservice:amount', 'currency'),
    field('platform.fieldservice:property', 'lookup', {indexed: false, referenceObject: 'platform.contacts:property'}),
    field('platform.fieldservice:secret', 'text', {access: {read: false, edit: false}}),
    field('platform.fieldservice:score', 'formula'),
  ],
} as unknown as ObjectDescription;

const base: WidgetModel = {kind: 'list', object: job, conditions: [], fields: [], order: null, compare: false};

describe('the fields the builder offers (ADR 0048 §4)', () => {
  it('lists the standard fields first, leaves out what the member cannot read, and filters only what the language allows', () => {
    const fields = builderFields(object);
    expect(fields.slice(0, 6).map(item => item.apiName)).toEqual(['name', 'owner', 'created_by', 'updated_by', 'created_at', 'updated_at']);
    expect(fields.some(item => item.apiName.endsWith(':secret'))).toBe(false);
    const filterable = Object.fromEntries(fields.map(item => [item.apiName, item.filterable]));
    expect(filterable['platform.fieldservice:notes']).toBe(false);
    expect(filterable['platform.fieldservice:score']).toBe(false);
    expect(filterable['platform.fieldservice:property']).toBe(true);
    expect(fields.find(item => item.apiName.endsWith(':status'))?.options.map(option => option.value)).toEqual(['unscheduled', 'done']);
  });

  it('offers "me" only on user fields, and periods on dates', () => {
    expect(operatorsFor('user')).toContain('me');
    expect(operatorsFor('text')).not.toContain('me');
    expect(operatorsFor('date')).toContain('period');
    expect(operatorsFor(undefined)).toEqual([]);
  });

  it('refuses a condition its field does not allow or that has no value', () => {
    const fields = builderFields(object);
    expect(conditionFits({field: 'owner', op: 'me'}, fields)).toBe(true);
    expect(conditionFits({field: 'platform.fieldservice:client_name', op: 'me'}, fields)).toBe(false);
    expect(conditionFits({field: 'platform.fieldservice:notes', op: 'empty'}, fields)).toBe(false);
    expect(conditionFits({field: 'platform.fieldservice:status', op: 'in', values: []}, fields)).toBe(false);
    expect(conditionFits({field: 'platform.fieldservice:status', op: 'in', values: ['old']}, fields)).toBe(false);
    expect(conditionFits({field: 'platform.fieldservice:client_name', op: 'is', text: ''}, fields)).toBe(false);
    expect(modelFits({...base, fields: ['name']}, fields)).toBe(false);
    expect(modelFits({...base, order: {field: 'platform.fieldservice:notes', descending: false}}, fields)).toBe(false);
  });
});

describe('the query a widget keeps', () => {
  it('writes a count, a list and a next as the cards of a plugin are written', () => {
    expect(writeQuery({...base, kind: 'count', conditions: [{field: 'owner', op: 'me'}, {field: 'created_at', op: 'period', period: 'TODAY'}]}))
      .toBe(`SELECT COUNT() FROM ${job} WHERE owner = $me AND created_at = TODAY`);
    expect(writeQuery({...base, fields: ['platform.fieldservice:client_name', 'created_at'], conditions: [{field: 'platform.fieldservice:status', op: 'in', values: ['unscheduled']}], order: {field: 'created_at', descending: false}}))
      .toBe(`SELECT name, platform.fieldservice:client_name, created_at FROM ${job} WHERE platform.fieldservice:status IN ('unscheduled') ORDER BY created_at`);
    expect(writeQuery({...base, kind: 'next', order: {field: 'platform.fieldservice:due', descending: true}}))
      .toBe(`SELECT name FROM ${job} ORDER BY platform.fieldservice:due DESC`);
  });

  it('writes every comparison', () => {
    const conditions: WidgetModel['conditions'] = [
      {field: 'owner', op: 'not_me'},
      {field: 'platform.fieldservice:property', op: 'empty'},
      {field: 'platform.fieldservice:property', op: 'not_empty'},
      {field: 'platform.fieldservice:status', op: 'not_in', values: ['done', 'unscheduled']},
      {field: 'platform.fieldservice:due', op: 'before', period: 'NEXT_N_DAYS:7'},
      {field: 'platform.fieldservice:due', op: 'after', period: 'LAST_WEEK'},
      {field: 'platform.fieldservice:client_name', op: 'is_not', text: 'Ana'},
      {field: 'platform.fieldservice:client_name', op: 'contains', text: '50%_off'},
      {field: 'platform.fieldservice:amount', op: 'ge', number: 12.5},
      {field: 'platform.fieldservice:amount', op: 'lt', number: -3},
    ];
    expect(writeQuery({...base, kind: 'count', conditions})).toBe(`SELECT COUNT() FROM ${job} WHERE owner != $me AND platform.fieldservice:property = null`
      + ' AND platform.fieldservice:property != null AND platform.fieldservice:status NOT IN (\'done\', \'unscheduled\')'
      + ' AND platform.fieldservice:due < NEXT_N_DAYS:7 AND platform.fieldservice:due > LAST_WEEK'
      + ' AND platform.fieldservice:client_name != \'Ana\' AND platform.fieldservice:client_name LIKE \'%50\\%\\_off%\''
      + ' AND platform.fieldservice:amount >= 12.5 AND platform.fieldservice:amount < -3');
  });

  it('escapes text so a value never ends its literal', () => {
    expect(textLiteral('O\'Brien \\ ok')).toBe('\'O\\\'Brien \\\\ ok\'');
    expect(textLiteral('line\nnext')).toBe('\'line\\nnext\'');
  });

  it('compares a count with the period before: yesterday, last week, last month', () => {
    const today: WidgetModel = {...base, kind: 'count', compare: true, conditions: [{field: 'owner', op: 'me'}, {field: 'created_at', op: 'period', period: 'THIS_WEEK'}]};
    expect(writeCompareQuery(today)).toBe(`SELECT COUNT() FROM ${job} WHERE owner = $me AND created_at = LAST_WEEK`);
    expect(writeCompareQuery({...today, compare: false})).toBeUndefined();
    expect(writeCompareQuery({...today, conditions: [{field: 'created_at', op: 'period', period: 'LAST_N_DAYS:7'}]})).toBeUndefined();
  });
});

describe('reading a widget back', () => {
  const samples: WidgetModel[] = [
    {...base, kind: 'count', conditions: [{field: 'owner', op: 'me'}, {field: 'created_at', op: 'period', period: 'TODAY'}], compare: true},
    {...base, kind: 'count', conditions: []},
    {...base, fields: ['platform.fieldservice:client_name'], conditions: [{field: 'platform.fieldservice:status', op: 'in', values: ['it\'s', 'a\\b']}], order: {field: 'created_at', descending: true}},
    {...base, kind: 'next', conditions: [
      {field: 'platform.fieldservice:client_name', op: 'contains', text: '100%_sure \'x\''},
      {field: 'platform.fieldservice:client_name', op: 'is', text: '%literal%'},
      {field: 'platform.fieldservice:amount', op: 'ne', number: 0.25},
      {field: 'platform.fieldservice:due', op: 'after', period: 'LAST_N_DAYS:30'},
      {field: 'platform.fieldservice:property', op: 'not_empty'},
    ]},
  ];

  it('reads back everything it writes', () => {
    for (const model of samples) {
      expect(readWidget(model.kind, writeQuery(model), model.fields, writeCompareQuery(model))).toEqual(model);
    }
  });

  it('reads a plugin card written the same way', () => {
    const query = 'SELECT name, platform.fieldservice:client_name, created_at FROM platform.fieldservice:job WHERE platform.fieldservice:status = \'unscheduled\' ORDER BY created_at';
    expect(readWidget('list', query, ['platform.fieldservice:client_name', 'created_at'])).toEqual({
      ...base, fields: ['platform.fieldservice:client_name', 'created_at'], conditions: [{field: 'platform.fieldservice:status', op: 'is', text: 'unscheduled'}], order: {field: 'created_at', descending: false},
    });
  });

  it('leaves any other text as text', () => {
    const other = [
      `SELECT COUNT() FROM ${job} WHERE owner = $me OR created_at = TODAY`,
      `SELECT COUNT() FROM ${job} WHERE (owner = $me)`,
      `SELECT COUNT() FROM ${job} GROUP BY owner`,
      `select count() from ${job}`,
      `SELECT COUNT() FROM ${job} WHERE created_at = 2026-10-11`,
      `SELECT COUNT() FROM ${job} WHERE name LIKE 'a%'`,
      `SELECT COUNT() FROM ${job} WHERE id IN (SELECT x FROM y)`,
      `SELECT COUNT() FROM ${job} WHERE name = 'open`,
      `SELECT COUNT() FROM ${job} LIMIT 5`,
      `SELECT COUNT() FROM ${job} WHERE amount = 1e3`,
    ];
    for (const query of other) expect(readWidget('count', query, [])).toBeUndefined();
    expect(readWidget('list', `SELECT created_at FROM ${job}`, ['created_at'])).toBeUndefined();
    expect(readWidget('list', `SELECT name, created_at FROM ${job}`, ['updated_at'])).toBeUndefined();
    expect(readWidget('list', `SELECT name FROM ${job} ORDER BY created_at ASC`, [])).toBeUndefined();
    expect(readWidget('count', `SELECT COUNT() FROM ${job} WHERE created_at = TODAY`, [], `SELECT COUNT() FROM ${job} WHERE created_at = LAST_WEEK`)).toBeUndefined();
  });
});
