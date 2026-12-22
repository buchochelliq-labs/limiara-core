import {createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode} from 'react';
import type {ConflictList, ConflictsClient} from './api';

/** Where the review lives in the shell. */
export const conflictsRoute = '/conflicts';

/** How often the shell looks again while the page is visible: the list is local to the device. */
const LOOK_AGAIN_MS = 60_000;

export type ConflictsState =
  | {status: 'loading'}
  | {status: 'ready'; list: ConflictList}
  | {status: 'error'; kind: 'denied' | 'locked' | 'failed'};

export type ConflictsRuntime = {client: ConflictsClient; state: ConflictsState; refresh: () => void};

const ConflictsContext = createContext<ConflictsRuntime | null>(null);

/** The host's conflict review, or `null` where the host offers none (the server, a local workspace). */
export const useConflicts = () => useContext(ConflictsContext);

/**
 * Loads the member's conflicts when the host offers them, and again when
 * the page becomes visible and every minute while it is, so the Today and
 * record-page notices follow syncs without the member doing anything.
 */
export function ConflictsProvider({client, children}: {client: ConflictsClient | null; children: ReactNode}) {
  const [state, setState] = useState<ConflictsState>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const refresh = useCallback(() => setAttempt(value => value + 1), []);
  const loaded = useRef(false);
  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    if (!loaded.current) setState({status: 'loading'});
    client.list(controller.signal)
      .then(list => { if (!controller.signal.aborted) { loaded.current = true; setState({status: 'ready', list}); } })
      .catch((reason: unknown) => {
        if (controller.signal.aborted) return;
        const kind = typeof reason === 'object' && reason !== null && 'kind' in reason ? (reason as {kind: unknown}).kind : undefined;
        setState({status: 'error', kind: kind === 'denied' ? 'denied' : kind === 'locked' ? 'locked' : 'failed'});
      });
    return () => controller.abort();
  }, [client, attempt]);
  useEffect(() => {
    if (!client) return;
    const visible = () => { if (document.visibilityState === 'visible') refresh(); };
    document.addEventListener('visibilitychange', visible);
    const timer = window.setInterval(visible, LOOK_AGAIN_MS);
    return () => { document.removeEventListener('visibilitychange', visible); window.clearInterval(timer); };
  }, [client, refresh]);
  const value = useMemo(() => client ? {client, state, refresh} : null, [client, state, refresh]);
  return <ConflictsContext.Provider value={value}>{children}</ConflictsContext.Provider>;
}
