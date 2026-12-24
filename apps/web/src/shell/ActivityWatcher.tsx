import {useContext} from 'react';
import {activityChangedEvent, type ActivityState} from '../device/activity';
import {ActivityContext} from '../device/activityContext';
import {useDeviceTaps} from './useDeviceTaps';

const isOn = (state: ActivityState) => state.activities.some(offer => offer.enabled);

/**
 * The page's half of the lock screen activity (ADR 0054 §2), mounted while
 * a workspace is open. It keeps the lock screen's label in the language
 * the app is in, and when the member taps the activity it opens the list
 * the record is in: the shell names only an object, never a record.
 * Nothing is rendered.
 */
export function ActivityWatcher({onOpen, retryAfterMs}: {onOpen: (object: string) => void; retryAfterMs?: number}) {
  useDeviceTaps(useContext(ActivityContext), activityChangedEvent, isOn, onOpen, retryAfterMs);
  return null;
}
