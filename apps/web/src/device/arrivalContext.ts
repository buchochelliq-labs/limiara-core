import {createContext} from 'react';
import {createArrivalClient, type ArrivalClient} from './arrival';
import {inDeviceShell} from './session';

/**
 * The arrival prompt's client: the native shell's in the app, none in a
 * browser, where nothing is offered. Tests provide their own.
 */
export const ArrivalContext = createContext<ArrivalClient | null>(inDeviceShell() ? createArrivalClient() : null);
