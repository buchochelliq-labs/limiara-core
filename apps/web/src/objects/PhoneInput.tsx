import {useEffect, useId, useState} from 'react';
import {TextField} from '../components/ui';
import {useT} from '../i18n';
import {ObjectsApiError, type ObjectsClient, type PhoneKind} from './api';
import {issueMessage} from './issues';

/** How long typing must pause before the number is checked. */
export const PHONE_CHECK_DELAY_MS = 400;

/** The fewest digits worth checking: fewer is a number still being typed. */
export const PHONE_CHECK_MIN_DIGITS = 3;

type Check =
  | {kind: 'idle'}
  | {kind: 'checking'}
  | {kind: 'valid'; phone: PhoneKind; number: string}
  | {kind: 'problem'; message: string};

const kindMessages = {mobile: 'phone_check.mobile', landline: 'phone_check.landline', other: 'phone_check.other'} as const;

/** Whether text holds enough digits to check. */
export function worthChecking(text: string): boolean {
  return (text.match(/\d/g) ?? []).length >= PHONE_CHECK_MIN_DIGITS;
}

/**
 * A phone field's input. Once the member pauses typing, the number is checked as a save would check it, in the
 * workspace's country, and the answer shows under the field: its kind and international form, or what is wrong with
 * it. The check never blocks typing or saving; the save checks again. A check that cannot reach the server shows nothing.
 */
export function PhoneInput({client, objectApiName, field, label, value, required, error, description, onChange}: {client: Pick<ObjectsClient, 'checkValue'>; objectApiName: string; field: string; label: string; value: string; required?: boolean; error?: string; description?: string; onChange: (value: string) => void}) {
  const t = useT();
  const id = useId();
  const statusId = `${id}-check`;
  const [check, setCheck] = useState<Check>({kind: 'idle'});

  useEffect(() => {
    if (!worthChecking(value)) {
      setCheck({kind: 'idle'});
      return undefined;
    }
    const controller = new AbortController();
    const timer = setTimeout(() => {
      setCheck({kind: 'checking'});
      client.checkValue(objectApiName, field, value, controller.signal).then(checked => {
        if (controller.signal.aborted) return;
        setCheck(checked.phone && typeof checked.value === 'string' ? {kind: 'valid', phone: checked.phone.kind, number: checked.value} : {kind: 'idle'});
      }, (reason: unknown) => {
        if (controller.signal.aborted) return;
        const issue = reason instanceof ObjectsApiError && reason.reason === 'invalid' ? reason.issues.find(item => item.field === field) ?? reason.issues[0] : undefined;
        setCheck(issue ? {kind: 'problem', message: issueMessage(issue, t)} : {kind: 'idle'});
      });
    }, PHONE_CHECK_DELAY_MS);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [client, objectApiName, field, value, t]);

  // The save's own error wins over the check's; the check's problem is a hint, never a refusal.
  const problem = !error && check.kind === 'problem' ? check.message : '';
  const status = check.kind === 'checking' ? t('phone_check.checking')
    : check.kind === 'valid' ? t(kindMessages[check.phone], {number: check.number})
    : problem;
  const describedBy = [description ? `${id}-description` : '', error ? `${id}-error` : '', statusId].filter(Boolean).join(' ');
  return <div className="object-phone">
    <TextField id={id} label={label} type="tel" autoComplete="tel" required={required} value={value} error={error} description={description} aria-invalid={error || problem ? true : undefined} aria-describedby={describedBy} onChange={event => onChange(event.target.value)} />
    <span id={statusId} role="status" aria-live="polite" className={problem ? 'ui-field__error object-phone__check' : 'ui-field__description object-phone__check'}>{status}</span>
  </div>;
}
