import {useEffect, useState} from 'react';
import {ObjectsApiError, type ObjectsClient} from '../objects/api';
import {REREAD_EVERY_MS} from './featureReads';
import {offersRecycleBin} from './navigation';
import type {ShellViewModel} from './types';

/**
 * Whether the menus offer the workspace's recycle bin: to every member who
 * can read an object (ADR 0056 §2). The navigation and the apps mostly show
 * one; only where they do not, as in an open workspace with empty menus, are
 * the member's objects asked for.
 */
export function useOffersRecycleBin(model: Pick<ShellViewModel, 'navigation' | 'apps'>, open: boolean, client: Pick<ObjectsClient, 'listObjects'>): boolean {
  const shown = offersRecycleBin(model.navigation, model.apps);
  const asks = open && !shown;
  const [reads, setReads] = useState<{client: typeof client; any: boolean} | null>(null);
  useEffect(() => {
    if (!asks) return;
    const controller = new AbortController();
    let waiting: number | undefined;
    // A failure that may pass is asked about again after a while, or once the app is back in front.
    const ask = () => {
      window.clearTimeout(waiting);
      waiting = undefined;
      client.listObjects(controller.signal).then(
        ({objects}) => { if (!controller.signal.aborted) setReads({client, any: objects.some(object => object.access.read)}); },
        reason => {
          const refused = reason instanceof ObjectsApiError && (reason.reason !== 'unavailable' || reason.code === 'auth.unauthenticated');
          if (!controller.signal.aborted && !refused) waiting = window.setTimeout(ask, REREAD_EVERY_MS);
        });
    };
    const back = () => { if (waiting !== undefined && document.visibilityState === 'visible') ask(); };
    ask();
    window.addEventListener('focus', back);
    document.addEventListener('visibilitychange', back);
    return () => {
      controller.abort();
      window.clearTimeout(waiting);
      window.removeEventListener('focus', back);
      document.removeEventListener('visibilitychange', back);
    };
  }, [client, asks]);
  return shown || (asks && reads?.client === client && reads.any);
}
