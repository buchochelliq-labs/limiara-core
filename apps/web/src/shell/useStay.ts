import {useEffect, useMemo, useRef} from 'react';
import {recycleBinRoute} from '../objects/binRoute';
import {createStay, type Stay} from '../objects/stay';
import {loadMemberId} from './data';
import {inDeviceShell} from '../device/session';

/**
 * How long the member stays in the workspace, for work that outlives its
 * page: it ends with the workspace, the member or the session (ADR 0056 §4).
 */
export function useStay(workspaceId: string, memberId: string, route: string): Stay {
  // Another member can sign in only in another tab or window, so only after this one lost the focus.
  const doubt = useRef(false);
  useEffect(() => {
    const away = () => { doubt.current = true; };
    window.addEventListener('blur', away);
    document.addEventListener('visibilitychange', away);
    return () => { window.removeEventListener('blur', away); document.removeEventListener('visibilitychange', away); };
  }, []);
  // The workspace is no part of the check, but what is done in one ends with it.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const stay = useMemo(() => createStay(async () => {
    if (!doubt.current || inDeviceShell()) return true;
    // Without an answer the restore itself finds out what is wrong.
    const id = await loadMemberId().catch(() => null);
    if (id === memberId && document.hasFocus()) doubt.current = false;
    return id === null || id === memberId;
  }), [workspaceId, memberId]);
  useEffect(() => () => stay.end(), [stay]);
  useEffect(() => {
    // What the member was told and left is not told again.
    if (route !== recycleBinRoute() && stay.last?.outcome) stay.last = null;
  }, [stay, route]);
  return stay;
}
