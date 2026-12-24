import {createContext} from 'react';
import {createReminderClient, type ReminderClient} from './reminders';
import {inDeviceShell} from './session';

/**
 * The reminders' client: the native shell's in the app, none in a browser,
 * where nothing is offered. Tests provide their own.
 */
export const RemindersContext = createContext<ReminderClient | null>(inDeviceShell() ? createReminderClient() : null);
