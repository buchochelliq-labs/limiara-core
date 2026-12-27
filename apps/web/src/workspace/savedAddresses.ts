import {createContext} from 'react';
import type {FoundAddress} from './addressLookup';

/** An address the workspace already has, with the name of a record that holds it and how it is written. */
export type SavedAddress = {record: string; text: string; address: FoundAddress};

/**
 * Finds the addresses already saved on a street, as the member, for the
 * second step of finding an address. The step that shows the address box
 * gives it; without one, none are offered. Nothing of it goes to the maps.
 */
export type FindSavedAddresses = (street: string, locality: string, signal: AbortSignal) => Promise<SavedAddress[]>;

export const SavedAddressesContext = createContext<FindSavedAddresses | null>(null);
