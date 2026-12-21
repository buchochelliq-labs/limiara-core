import {WorkspaceSettingsError, type AddressLookupPlatform, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';

/**
 * Address lookup as the device shell answers it at
 * `/api/device/address-lookup` (ADR 0046 §4): whether the device has maps
 * to ask, whether the open workspace turned lookup on, and whether it has
 * decided at all. The browser has no such route: there it reads as not
 * available.
 */
export type AddressLookupState = {
  /** The device has maps to ask. */
  available: boolean;
  /** The workspace turned lookup on for this platform. */
  on: boolean;
  /** The workspace decided, on or off; while it has not, lookup is off and the place step may ask. */
  decided: boolean;
  /** Who suggests addresses ("Apple Maps"), as the shell names it. */
  provider: string | null;
};

export const notAvailable: AddressLookupState = {available: false, on: false, decided: true, provider: null};

export const addressLookupStatePath = '/api/device/address-lookup';

/** Reads the device's address lookup state; anything unexpected reads as not available. */
export async function readAddressLookupState(fetcher: typeof fetch = (...args) => fetch(...args), signal?: AbortSignal): Promise<AddressLookupState> {
  try {
    const response = await fetcher(addressLookupStatePath, {signal, headers: {accept: 'application/json'}});
    if (!response.ok) return notAvailable;
    const body = await response.json() as {available?: unknown; on?: unknown; decided?: unknown; provider?: unknown};
    if (body.available !== true) return notAvailable;
    return {
      available: true,
      on: body.on === true,
      // An older shell does not say: treat it as decided, so nothing is asked.
      decided: body.decided !== false,
      provider: typeof body.provider === 'string' && body.provider !== '' ? body.provider : null,
    };
  } catch {
    return notAvailable;
  }
}

/**
 * Each platform's maps provider, and who what is typed is sent to (ADR
 * 0046 §4, §4.3). Only the iPhone has one yet; the others come with their
 * platforms.
 */
export const addressLookupProviders: Partial<Record<AddressLookupPlatform, {provider: string; company: string}>> = {
  ios: {provider: 'Apple Maps', company: 'Apple'},
};

/** The platforms the settings offer now: those with a provider. */
export const offeredAddressLookupPlatforms: readonly AddressLookupPlatform[] = ['ios'];

/**
 * Saves one platform's decision, unless someone already decided the
 * platform while the question was open: their decision stands and is
 * returned. A version conflict reads the settings again and tries once
 * more, with the same rule.
 */
export async function decideAddressLookup(client: WorkspaceSettingsClient, platform: AddressLookupPlatform, on: boolean): Promise<WorkspaceSettings> {
  const first = await client.get();
  if (typeof first.addressLookup[platform] === 'boolean') return first;
  try {
    return await client.setAddressLookup({[platform]: on}, first.version);
  } catch (reason) {
    if (!(reason instanceof WorkspaceSettingsError) || reason.problem !== 'conflict') throw reason;
    const again = await client.get();
    if (typeof again.addressLookup[platform] === 'boolean') return again;
    return client.setAddressLookup({[platform]: on}, again.version);
  }
}
