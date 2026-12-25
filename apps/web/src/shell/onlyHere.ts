import {createContext, useContext} from 'react';

/**
 * Whether the open workspace is kept only on this device (ADR 0024,
 * "Standalone workspaces"): one member, no server. The shell provides it to
 * its pages, which leave out what has no meaning there, such as sharing.
 */
export const OnlyHereContext = createContext(false);

export const useOnlyHere = (): boolean => useContext(OnlyHereContext);
