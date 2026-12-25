import {useContext, useEffect, useState} from 'react';
import {FEATURES_CHANGED_EVENT} from '../../device/DeviceGate';
import {FilesLockedContext} from '../../shell/FilesLocked';
import type {FilesClient, FilesOnTheirWay} from './client';

/** Sent on the window when an image was handed to the app, or a refusal was seen: who shows them asks again. */
export const FILES_CHANGED_EVENT = 'limiara:files-changed';
export const filesChanged = () => { window.dispatchEvent(new Event(FILES_CHANGED_EVENT)); };

/** How often the page asks while an image is on its way, and otherwise. */
export const WAITING_LOOK_MS = 3_000;
export const LOOK_MS = 60_000;

const none: FilesOnTheirWay = {waiting: [], refused: []};

/**
 * The images the app holds and has yet to save, and those it had to give up
 * with nobody there to hear it. Asked for when the page appears, comes back
 * or is unlocked, and again while it is open; never while it is locked.
 */
export function useOnTheirWay(files: FilesClient | null): FilesOnTheirWay {
  const covered = useContext(FilesLockedContext);
  const [found, setFound] = useState(none);
  const [look, setLook] = useState(0);
  const some = found.waiting.length > 0;
  useEffect(() => {
    if (!files || covered) return;
    const controller = new AbortController();
    files.onTheirWay(controller.signal)
      .then(value => { if (!controller.signal.aborted) setFound(value); })
      // What was there before stays: not being able to ask changes nothing.
      .catch(() => undefined);
    return () => controller.abort();
  }, [files, covered, look]);
  useEffect(() => {
    if (!files) return;
    const again = () => { if (document.visibilityState === 'visible') setLook(value => value + 1); };
    const events = [FEATURES_CHANGED_EVENT, FILES_CHANGED_EVENT];
    document.addEventListener('visibilitychange', again);
    for (const event of events) window.addEventListener(event, again);
    const timer = window.setInterval(again, some ? WAITING_LOOK_MS : LOOK_MS);
    return () => {
      document.removeEventListener('visibilitychange', again);
      for (const event of events) window.removeEventListener(event, again);
      window.clearInterval(timer);
    };
  }, [files, some]);
  return found;
}
