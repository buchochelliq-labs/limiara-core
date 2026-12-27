import {useEffect, useRef, useState} from 'react';
import {AddressLookupError, type AddressLookupClient, type AddressLookupProblem, type AddressSuggestion} from './addressLookup';

/** How long to wait when the shell says lookups come too fast, and how often to ask again. */
const TOO_FAST_WAIT_MS = 1_000;
const TOO_FAST_TRIES = 3;

/**
 * Suggestions for `query` after the shell's pause, or none while it is
 * `null`. Each text is asked for once: the last answer is kept while its
 * step is out of sight, so going back to it asks nothing.
 *
 * `found` stays while the next text is on its way; `answered` says whether
 * it is the answer to `query`. One refused as too fast was never sent, so
 * it is asked again; any other failure waits until the member types.
 */
export function useSuggestions({client, query, pauseMs, onProblem}: {client: AddressLookupClient | undefined; query: string | null; pauseMs: number; onProblem: (problem: AddressLookupProblem | null) => void}): {found: AddressSuggestion[]; answered: boolean; searching: boolean; clear: () => void} {
  const [answer, setAnswer] = useState<{query: string; found: AddressSuggestion[]} | null>(null);
  const [searching, setSearching] = useState(false);
  const kept = useRef(answer);
  kept.current = answer;
  const tell = useRef(onProblem);
  tell.current = onProblem;
  useEffect(() => {
    if (!client || query === null || kept.current?.query === query) { setSearching(false); return; }
    const controller = new AbortController();
    let timer = 0;
    const ask = async (tries: number) => {
      setSearching(true);
      try {
        const found = await client.suggest(query, controller.signal);
        if (controller.signal.aborted) return;
        setAnswer({query, found});
        tell.current(null);
      } catch (reason) {
        if (controller.signal.aborted) return;
        const problem = reason instanceof AddressLookupError ? reason.problem : 'unavailable';
        if (problem === 'too_fast' && tries > 1) { timer = window.setTimeout(() => void ask(tries - 1), TOO_FAST_WAIT_MS); return; }
        setAnswer(null);
        tell.current(problem === 'too_fast' ? 'failed' : problem);
      }
      setSearching(false);
    };
    timer = window.setTimeout(() => void ask(TOO_FAST_TRIES), pauseMs);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [client, query, pauseMs]);
  return {found: query === null ? [] : answer?.found ?? [], answered: query !== null && answer?.query === query, searching, clear: () => setAnswer(null)};
}
