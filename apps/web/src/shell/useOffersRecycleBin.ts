import {useEffect, useState} from 'react';
import type {ObjectsClient} from '../objects/api';
import {offersRecycleBin} from './navigation';
import type {ShellViewModel} from './types';

/**
 * Whether the menus offer the workspace's recycle bin: to every member who
 * can read an object (ADR 0056 §2). The navigation and the apps mostly show
 * one; only where they do not are the member's objects asked for.
 */
export function useOffersRecycleBin(model: Pick<ShellViewModel, 'status' | 'navigation' | 'apps'>, client: Pick<ObjectsClient, 'listObjects'>): boolean {
  const shown = offersRecycleBin(model.navigation, model.apps);
  const asks = model.status === 'ready' && !shown;
  const [reads, setReads] = useState<{client: typeof client; any: boolean} | null>(null);
  useEffect(() => {
    if (!asks) return;
    const controller = new AbortController();
    // Without an answer there is no entry; an object's own list still leads to the page.
    client.listObjects(controller.signal).then(({objects}) => { if (!controller.signal.aborted) setReads({client, any: objects.some(object => object.access.read)}); }, () => undefined);
    return () => controller.abort();
  }, [client, asks]);
  return shown || (asks && reads?.client === client && reads.any);
}
