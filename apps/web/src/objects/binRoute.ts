/** The workspace's one recycle bin (ADR 0056); with a type, one object's records of it. */
export const recycleBinRoute = (apiName?: string) => apiName === undefined ? '/recycle-bin' : `/recycle-bin?type=${encodeURIComponent(apiName)}`;

/**
 * Where an object's own recycle bin was before the workspace had one
 * (`/o/{object}?view=recycle-bin`, ADR 0055 §5), as the page's address now;
 * undefined for any other address.
 */
export function movedBinRoute(route: string, search = ''): string | undefined {
  const object = route.match(/^\/o\/([^/]+)$/)?.[1];
  if (object === undefined || new URLSearchParams(search).get('view') !== 'recycle-bin') return undefined;
  try {
    return recycleBinRoute(decodeURIComponent(object));
  } catch {
    return recycleBinRoute(object);
  }
}
