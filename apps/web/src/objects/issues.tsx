import React from 'react';
import {useT, type MessageId, type MessageValues} from '../i18n';
import {ObjectsApiError, type ObjectDescription, type ValidationIssue} from './api';

/** The issue codes the shell words itself, in the member's language; any other issue shows the server's own detail. */
const ISSUE_MESSAGES: Readonly<Record<string, MessageId>> = {
  'records.phone_invalid': 'issue.records.phone_invalid',
  'records.phone_country_code_needed': 'issue.records.phone_country_code_needed',
  'records.email_invalid': 'issue.records.email_invalid',
  'records.url_invalid': 'issue.records.url_invalid',
  'records.value_invalid': 'issue.records.value_invalid',
  'records.date_invalid': 'issue.records.date_invalid',
  'records.date_time_invalid': 'issue.records.date_time_invalid',
  'records.number_out_of_range': 'issue.records.number_out_of_range',
  'records.picklist_value': 'issue.records.picklist_value',
  'records.reference_invalid': 'issue.records.reference_invalid',
  'records.address_reference_invalid': 'issue.records.address_reference_invalid',
  'records.address_part_unknown': 'issue.records.address_part_unknown',
  'records.value_required': 'issue.records.value_required',
  'records.field_unknown': 'issue.records.field_unknown',
  'records.field_not_writable': 'issue.records.field_not_writable',
  'records.validation_rule_too_many': 'issue.records.validation_rule_too_many',
};

/** Formats a catalogue message, as `useT` returns. */
export type Translate = (id: MessageId) => string;

/** A validation issue as text: translated by its stable code when the shell knows it, else the server's `detail`. */
export function issueMessage(issue: ValidationIssue, t: Translate): string {
  const id = Object.hasOwn(ISSUE_MESSAGES, issue.code) ? ISSUE_MESSAGES[issue.code] : undefined;
  return id ? t(id) : issue.detail;
}

/**
 * An issue on its own, away from its field: the shell's words name no
 * field ("This field is required."), so the field's label goes before them,
 * as in the form's list. The server's own detail, a rule's message for
 * example, is already a whole sentence, and stands as it is. A field the
 * description leaves out, which the member may not read, is not named.
 */
export function fieldIssueMessage(issue: ValidationIssue, object: Pick<ObjectDescription, 'fields' | 'nameLabel'>, t: (id: MessageId, values?: MessageValues) => string): string {
  const words = issueMessage(issue, t);
  if (issue.field === 'record' || !Object.hasOwn(ISSUE_MESSAGES, issue.code)) return words;
  const label = object.fields.find(field => field.apiName === issue.field)?.label ?? (issue.field === 'name' ? object.nameLabel : undefined);
  return label === undefined ? words : t('common.label_value', {label, value: words});
}

/** A failed save as a summary message and the issues to list under it. */
export function issuesText(error: unknown, fallback: string): {message: string; issues: ValidationIssue[]} {
  if (error instanceof ObjectsApiError) {
    if (error.reason === 'invalid') return {message: 'Some values need attention.', issues: error.issues};
    if (error.code === 'objects.duplicate_api_name') return {message: 'That API name is already used. Choose another name.', issues: []};
    if (error.code === 'objects.object_referenced') return {message: 'Other objects have lookups to this one. Delete those fields first.', issues: []};
    if (error.code === 'objects.object_in_use') return {message: 'An automation creates records of this object. Change or delete it first.', issues: []};
    if (error.code === 'objects.field_in_use') return {message: 'A validation rule, formula field or automation uses this field. Change or delete it first.', issues: []};
    if (error.code === 'automations.duplicate_name') return {message: 'Another automation on this object has that name. Choose another name.', issues: []};
    if (error.code === 'quick_actions.duplicate_name') return {message: 'Another quick action on this object has that name. Choose another name.', issues: []};
    if (error.code === 'rules.duplicate_name') return {message: 'Another rule on this object has that name. Choose another name.', issues: []};
    return {message: error.message, issues: []};
  }
  return {message: fallback, issues: []};
}

export function Issues({issues}: {issues: ValidationIssue[]}) {
  const t = useT();
  return issues.length ? <ul>{issues.map(issue => <li key={`${issue.field}-${issue.code}`}>{issue.field}: {issueMessage(issue, t)}</li>)}</ul> : null;
}
