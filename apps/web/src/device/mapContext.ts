import {createContext} from 'react';
import {createDeviceMapClient, type DeviceMapClient} from './map';
import {inDeviceShell} from './session';

/**
 * The phone's map: the native shell's in the app, none in a browser, where
 * no map is offered. Tests provide their own.
 */
export const DeviceMapContext = createContext<DeviceMapClient | null>(inDeviceShell() ? createDeviceMapClient() : null);
