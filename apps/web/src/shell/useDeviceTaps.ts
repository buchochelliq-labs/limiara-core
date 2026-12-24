import {useEffect, useRef} from 'react';
import {useLanguage} from '../i18n';

/** What the phone shows for the app, as far as following taps on it needs. */
type Shown = {available: boolean; language: string | null};
type ShownClient<State extends Shown> = {
  state(language?: string, signal?: AbortSignal): Promise<State>;
  change(change: {language?: string}): Promise<State>;
  nextOpened(signal?: AbortSignal): Promise<string | null>;
};

/** The shell holds a request for the next tap some 25 seconds: an empty answer sooner than this came at once. */
const atOnceMs = 1000;
/** The pause before asking again after one, short enough that a tap still opens its list soon. */
const pauseMs = 300;

function wait(milliseconds: number, signal: AbortSignal): Promise<void> {
  return new Promise(resolve => {
    if (signal.aborted) { resolve(); return; }
    const timer = window.setTimeout(done, milliseconds);
    function done() { window.clearTimeout(timer); signal.removeEventListener('abort', done); resolve(); }
    signal.addEventListener('abort', done);
  });
}

/**
 * The page's half of what the phone shows for the app (ADR 0054 §2, §6).
 * While the member has something on, it keeps the phone's words in the
 * language the app is in, and when they tap one it calls `onOpen` with the
 * object whose list opens: the shell names only an object, never a record.
 * `changedEvent` on the window says the setting changed.
 */
export function useDeviceTaps<State extends Shown>(client: ShownClient<State> | null, changedEvent: string, isOn: (state: State) => boolean, onOpen: (object: string) => void, retryAfterMs = 5000) {
  const {language} = useLanguage();
  const latest = useRef({isOn, onOpen});
  latest.current = {isOn, onOpen};
  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    const {signal} = controller;
    let changed = false;
    let wake: (() => void) | undefined;
    const onChange = () => { changed = true; wake?.(); };
    window.addEventListener(changedEvent, onChange);
    signal.addEventListener('abort', () => wake?.());
    void (async () => {
      while (!signal.aborted) {
        changed = false;
        let state: State;
        try {
          state = await client.state(undefined, signal);
        } catch {
          await wait(retryAfterMs, signal);
          continue;
        }
        if (signal.aborted || !state.available) return;
        if (!latest.current.isOn(state)) {
          // Off: nothing is asked of the shell until the member changes it.
          if (!changed && !signal.aborted) await new Promise<void>(resolve => { wake = resolve; });
          wake = undefined;
          continue;
        }
        // The phone's words follow the language the app is in.
        if (state.language !== language) await client.change({language}).catch(() => undefined);
        while (!signal.aborted && !changed) {
          try {
            const asked = performance.now();
            const object = await client.nextOpened(signal);
            if (object && !signal.aborted) latest.current.onOpen(object);
            else if (performance.now() - asked < atOnceMs) await wait(pauseMs, signal);
          } catch {
            await wait(retryAfterMs, signal);
            break;
          }
        }
      }
    })();
    return () => { controller.abort(); window.removeEventListener(changedEvent, onChange); };
  }, [client, changedEvent, language, retryAfterMs]);
}
