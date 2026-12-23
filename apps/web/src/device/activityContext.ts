import {createContext} from 'react';
import {createActivityClient, type ActivityClient} from './activity';
import {inDeviceShell} from './session';

/**
 * The lock screen activity's client: the native shell's in the app, none
 * in a browser, where nothing is offered. Tests provide their own.
 */
export const ActivityContext = createContext<ActivityClient | null>(inDeviceShell() ? createActivityClient() : null);
