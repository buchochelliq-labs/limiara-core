import {useContext, useEffect, useRef} from 'react';
import {activityChangedEvent, type ActivityState} from '../device/activity';
import {ActivityContext} from '../device/activityContext';
import {useLanguage} from '../i18n';

function wait(milliseconds: number, signal: AbortSignal): Promise<void> {
  return new Promise(resolve => {
    if (signal.aborted) { resolve(); return; }
    const timer = window.setTimeout(done, milliseconds);
    function done() { window.clearTimeout(timer); signal.removeEventListener('abort', done); resolve(); }
    signal.addEventListener('abort', done);
  });
}

/**
 * The page's half of the lock screen activity (ADR 0054 §2), mounted while
 * a workspace is open. It keeps the lock screen's label in the language
 * the app is in, and when the member taps the activity it opens the list
 * the record is in: the shell names only an object, never a record.
 * Nothing is rendered.
 */
export function ActivityWatcher({onOpen, retryAfterMs = 5000}: {onOpen: (object: string) => void; retryAfterMs?: number}) {
  const client = useContext(ActivityContext);
  const {language} = useLanguage();
  const open = useRef(onOpen);
  open.current = onOpen;
  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    const {signal} = controller;
    let changed = false;
    const onChange = () => { changed = true; };
    window.addEventListener(activityChangedEvent, onChange);
    void (async () => {
      while (!signal.aborted) {
        changed = false;
        let state: ActivityState;
        try {
          state = await client.state(undefined, signal);
        } catch {
          await wait(retryAfterMs, signal);
          continue;
        }
        if (signal.aborted || !state.available) return;
        if (!state.activities.some(offer => offer.enabled)) {
          // Off: looked at again when the member changes it, or in a while.
          for (let waited = 0; waited < 60 && !changed && !signal.aborted; waited += 1) await wait(1000, signal);
          continue;
        }
        // The lock screen's label follows the language the app is in.
        if (state.language !== language) await client.change({language}).catch(() => undefined);
        while (!signal.aborted && !changed) {
          try {
            const object = await client.nextOpened(signal);
            if (object && !signal.aborted) open.current(object);
          } catch {
            await wait(retryAfterMs, signal);
            break;
          }
        }
      }
    })();
    return () => { controller.abort(); window.removeEventListener(activityChangedEvent, onChange); };
  }, [client, language, retryAfterMs]);
  return null;
}
