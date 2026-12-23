import {useContext} from 'react';
import {remindersChangedEvent, type ReminderState} from '../device/reminders';
import {RemindersContext} from '../device/remindersContext';
import {useDeviceTaps} from './useDeviceTaps';

const isOn = (state: ReminderState) => state.reminders.some(offer => offer.enabled);

/**
 * The page's half of the reminders (ADR 0054 §6), mounted while a
 * workspace is open. It keeps the notices in the language the app is in,
 * and when the member taps one it opens the list its record is in: the
 * shell names only an object, never a record. Nothing is rendered.
 */
export function ReminderWatcher({onOpen, retryAfterMs}: {onOpen: (object: string) => void; retryAfterMs?: number}) {
  useDeviceTaps(useContext(RemindersContext), remindersChangedEvent, isOn, onOpen, retryAfterMs);
  return null;
}
