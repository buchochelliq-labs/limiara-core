import {useCallback, useEffect, useRef, useState} from 'react';
import {AddressLookupError, type AddressLookupClient, type PlaceRow, type PlaceStep} from './addressLookup';

/** What is listed: a step's rows under the row picked before it, that fit a text. */
export type ListQuestion = {step: PlaceStep; under?: string; text: string};

/** How long to wait after a key: the list is on the device, so this only spares it work. */
const PAUSE_MS = 100;

type Answer = {key: string; rows: PlaceRow[]; total: number};
const placeOf = ({step, under}: ListQuestion) => JSON.stringify([step, under ?? '']);
const keyOf = (question: ListQuestion) => `${placeOf(question)}${question.text}`;

/**
 * The rows for `question` from the list on the device, a page at a time, or
 * none while it is `null`. The rows for the last text stay while the next
 * ones come; those of another step do not. `onChanged` is told when the
 * row picked before is of a list that is no longer there.
 */
export function usePlaceList({client, question, onChanged}: {client: AddressLookupClient | undefined; question: ListQuestion | null; onChanged: () => void}) {
  const [answer, setAnswer] = useState<Answer | null>(null);
  const [searching, setSearching] = useState(false);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const changed = useRef(onChanged);
  changed.current = onChanged;
  const kept = useRef(answer);
  kept.current = answer;
  const pending = useRef<AbortController | null>(null);
  const key = question && keyOf(question);
  const asked = useRef(question);
  asked.current = question;

  const ask = useCallback(async (now: ListQuestion, before: PlaceRow[], controller: AbortController) => {
    if (!client) return;
    setSearching(true);
    try {
      const {rows, total} = await client.list({...now, skip: before.length}, controller.signal);
      if (controller.signal.aborted) return;
      setAnswer({key: keyOf(now), rows: [...before, ...rows], total});
      setFailed(false);
    } catch (reason) {
      if (controller.signal.aborted) return;
      if (reason instanceof AddressLookupError && reason.problem === 'list_changed') changed.current();
      else setFailed(true);
    }
    setSearching(false);
  }, [client]);

  useEffect(() => {
    const now = asked.current;
    pending.current?.abort();
    setFailed(false);
    if (!now || kept.current?.key === key) { setSearching(false); return; }
    const controller = new AbortController();
    pending.current = controller;
    // The first page of a step is wanted at once; a text may still be on its way.
    const timer = window.setTimeout(() => void ask(now, [], controller), now.text === '' ? 0 : PAUSE_MS);
    return () => { window.clearTimeout(timer); pending.current?.abort(); };
  }, [ask, key, attempt]);

  const here = question && answer?.key.startsWith(placeOf(question)) ? answer : null;
  return {
    rows: here?.rows ?? [],
    total: here?.total ?? 0,
    /** The rows are those of this very question. */
    answered: here !== null && here.key === key,
    searching,
    failed,
    retry: () => setAttempt(value => value + 1),
    more: async () => {
      if (!question || !here || here.key !== key || searching) return;
      const controller = new AbortController();
      pending.current = controller;
      await ask(question, here.rows, controller);
    },
  };
}
