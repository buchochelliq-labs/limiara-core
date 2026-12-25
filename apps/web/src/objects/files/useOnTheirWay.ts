import {useContext, useEffect, useState} from 'react';
import {FEATURES_CHANGED_EVENT} from '../../device/DeviceGate';
import {FilesLockedContext} from '../../shell/FilesLocked';
import type {FilePlace, FilesClient, FilesOnTheirWay} from './client';

/** Sent on the window when an image was handed to the app, or a refusal was seen: who shows them asks again. */
export const FILES_CHANGED_EVENT = 'limiara:files-changed';
export const filesChanged = () => { window.dispatchEvent(new Event(FILES_CHANGED_EVENT)); };

/** The fields whose photos are being added on a page that is still there: it tells what is lost itself. */
const heard = new Map<string, number>();
/** What a page has told of already, whether or not the app could be told so. */
const told = new Set<string>();
/** Of which the app is being told right now. */
const telling = new Set<string>();
const keyOf = ({object, record, field}: FilePlace) => JSON.stringify([object, record, field]);

/** Says that a page waits for photos being added to `place`; the answer ends that. */
export function hear(place: FilePlace): () => void {
  const key = keyOf(place);
  heard.set(key, (heard.get(key) ?? 0) + 1);
  let over = false;
  return () => {
    if (over) return;
    over = true;
    const left = (heard.get(key) ?? 1) - 1;
    if (left > 0) heard.set(key, left); else heard.delete(key);
  };
}

/** The page tells the member of these lost photos, so the notice does not. */
export function toldHere(files: FilesClient, lost: readonly (string | null)[]): void {
  for (const file of lost) {
    if (!file) continue;
    told.add(file);
    tell(files, file);
  }
}

/** Not heard by the app, as while it is locked, this is said again at the next look: a page opened anew would else tell of it again. */
function tell(files: FilesClient, file: string): void {
  if (telling.has(file)) return;
  telling.add(file);
  void files.seen(file).catch(() => undefined).finally(() => telling.delete(file));
}

/** Whether a page tells the member of this lost image, so that the notice need not. */
export const isToldHere = (one: FilesOnTheirWay['refused'][number]) => told.has(one.file) || heard.has(keyOf(one));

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
      .then(value => {
        if (controller.signal.aborted) return;
        setFound(value);
        for (const {file} of value.refused) if (told.has(file)) tell(files, file);
      })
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
