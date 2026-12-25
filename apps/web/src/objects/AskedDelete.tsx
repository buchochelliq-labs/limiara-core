/** Deleting one thing of a list for good, once the member was asked and said yes. */
import {useEffect, useRef, useState, type ReactNode, type RefObject} from 'react';
import {Alert, Button} from '../components/ui';
import {quote, useT, type MessageId} from '../i18n';
import {ObjectsApiError} from './api';
import {afterQuestion, Question} from './Question';

/** How long the question waits to be told what goes with the thing: without it, it says that it could not be checked. */
const CHECK_MS = 5_000;
/** How long a deletion may go without an answer. */
const DELETE_MS = 30_000;

/** Does the work, which fails and is stopped when it takes too long, whether or not it heeds its signal. */
async function within<Value>(ms: number, controller: AbortController, work: (signal: AbortSignal) => Promise<Value>): Promise<Value> {
  let late: ReturnType<typeof setTimeout> | undefined;
  const over = new Promise<never>((_, reject) => { late = setTimeout(() => { reject(new Error('no answer in time')); controller.abort(); }, ms); });
  try {
    return await Promise.race([work(controller.signal), over]);
  } finally {
    clearTimeout(late);
  }
}

/** What is said of a deletion, in the words of what is deleted. Each may name it as `{name}`. */
export type DeleteWords = {
  ask: MessageId;
  confirm: MessageId;
  deleting: MessageId;
  done: MessageId;
  changed: MessageId;
  gone: MessageId;
  denied: MessageId;
  serverOnly: MessageId;
  noAnswer: MessageId;
  failed: MessageId;
  /** Refusals of its own, by code. */
  refusals: Partial<Record<string, Refusal>>;
};

/** Why it was not deleted, or may have been, and whether what the page shows of it may be out of date. */
type Refusal = {id: MessageId; stale: boolean};

function refusal(reason: unknown, words: DeleteWords): Refusal {
  // An answer that was cut off, or never came: the server may have deleted it.
  if (!(reason instanceof ObjectsApiError)) return {id: words.noAnswer, stale: true};
  if (reason.code === 'records.version_conflict') return {id: words.changed, stale: true};
  if (reason.reason === 'missing') return {id: words.gone, stale: true};
  const own = reason.code ? words.refusals[reason.code] : undefined;
  if (own) return own;
  if (reason.code === 'auth.permission_denied') return {id: words.denied, stale: false};
  if (reason.code === 'sync.server_only') return {id: words.serverOnly, stale: false};
  if (reason.reason === 'unavailable') return {id: words.noAnswer, stale: false};
  return {id: words.failed, stale: false};
}

type Run = {key: string; step: 'checking' | 'deleting'};
type Asked<Item, Told> = {
  item: Item;
  /** What the check told; null when it could not. */
  told: Told | null;
  opener: Element | null;
};

/** Where the focus goes once a list that loads has loaded: to the Delete of one item, or to the list's heading. */
type Owed = {key: string | null};
type Kind = 'field' | 'rule' | 'action' | 'automation';

export type AskedDelete<Item> = {
  kind: Kind;
  run: Run | null;
  ask: (item: Item, opener: Element) => void;
  /** The question, and what is under way for a screen reader. */
  view: ReactNode;
  owed: RefObject<Owed | null>;
};

/** The Delete of an item as the page shows it now: a list that loaded again has drawn it anew. */
const buttonOf = (kind: Kind, key: string) => [...document.querySelectorAll<HTMLElement>(`[data-delete-kind="${kind}"]`)].find(button => button.getAttribute('data-delete') === key) ?? null;
const focusLost = () => document.activeElement === null || document.activeElement === document.body;

/**
 * Deletes one of `items` at a time, once the member said yes. `items` are as
 * last loaded, undefined while they load.
 */
export function useAskedDelete<Item, Told = never>({kind, items, keyOf, nameOf, words, check, checking: checkingText, body, remove, onStart, onDone}: {
  kind: Kind;
  /** Needed only with a check, during which they may load again. */
  items?: readonly Item[] | undefined;
  keyOf: (item: Item) => string;
  nameOf: (item: Item) => string;
  words: DeleteWords;
  /** Finds out what goes with it, to be told in the question; without it the question opens at once. */
  check?: (item: Item, signal: AbortSignal) => Promise<Told>;
  checking?: MessageId;
  /** What the question says. */
  body: (item: Item, told: Told | null) => ReactNode;
  remove: (item: Item, signal: AbortSignal) => Promise<void>;
  /** A deletion starts: what the page said of the last one no longer holds. */
  onStart: () => void;
  /** Told what to say, and whether to load the items again. */
  onDone: (message: string, reload: boolean, deleted: Item | null) => void;
}): AskedDelete<Item> {
  const t = useT();
  const [run, setRun] = useState<Run | null>(null);
  const [asked, setAsked] = useState<Asked<Item, Told> | null>(null);
  // Refs, since two taps can come before the page shows the first.
  const checking = useRef<{opener: Element; controller: AbortController} | null>(null);
  const deleting = useRef(false);
  const left = useRef(false);
  const owed = useRef<Owed | null>(null);
  const latest = useRef(items);
  useEffect(() => { latest.current = items; });

  useEffect(() => {
    left.current = false;
    const stop = () => {
      const check = checking.current;
      checking.current = null;
      check?.controller.abort();
      return check !== null;
    };
    // A question that comes late must not open over something else the member started meanwhile.
    const elsewhere = (event: Event) => {
      const target = event.target;
      if (!(target instanceof Element) || checking.current?.opener.contains(target)) return;
      if (event.type === 'click' && !target.closest('a, button, input, select, textarea, label, summary, [role="button"]')) return;
      if (stop()) setRun(null);
    };
    document.addEventListener('click', elsewhere, true);
    document.addEventListener('input', elsewhere, true);
    return () => {
      left.current = true;
      stop();
      document.removeEventListener('click', elsewhere, true);
      document.removeEventListener('input', elsewhere, true);
    };
  }, []);

  // The question gives the focus back to the button it was asked with, unless the list loaded again behind it.
  const answeredFor = useRef<string | null>(null);
  useEffect(() => {
    const key = answeredFor.current;
    answeredFor.current = asked && keyOf(asked.item);
    if (asked || key === null || !focusLost()) return;
    const button = buttonOf(kind, key);
    if (button) button.focus(); else owed.current = {key};
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [asked]);

  const ask = async (item: Item, opener: Element) => {
    if (checking.current || deleting.current) return;
    owed.current = null;
    if (!check) { setAsked({item, told: null, opener}); return; }
    const key = keyOf(item);
    const mine = {opener, controller: new AbortController()};
    checking.current = mine;
    setRun({key, step: 'checking'});
    // It is only told: whatever keeps it from coming, the member may still delete the item, and the server decides.
    const told = await within(CHECK_MS, mine.controller, signal => check(item, signal)).catch(() => null);
    if (checking.current !== mine) return;
    checking.current = null;
    setRun(null);
    // The items may have loaded again meanwhile, with another version, or without this one.
    const now = latest.current ? latest.current.find(other => keyOf(other) === key) : item;
    if (!now) { onDone(t(words.gone, {name: nameOf(item)}), false, null); return; }
    setAsked({item: now, told, opener: opener.isConnected ? opener : buttonOf(kind, key)});
  };
  const confirmed = async (item: Item) => {
    setAsked(null);
    if (deleting.current) return;
    deleting.current = true;
    onStart();
    setRun({key: keyOf(item), step: 'deleting'});
    let id = words.done;
    let reload = true;
    try {
      await within(DELETE_MS, new AbortController(), signal => remove(item, signal));
    } catch (reason) {
      ({id, stale: reload} = refusal(reason, words));
    }
    deleting.current = false;
    if (left.current) return;
    setRun(null);
    if (reload) owed.current = {key: null};
    onDone(t(id, {name: nameOf(item)}), reload, id === words.done ? item : null);
  };

  return {
    kind,
    owed,
    run,
    ask: (item, opener) => void ask(item, opener),
    view: <>
      <div className="sr-only" role="status">{run?.step === 'deleting' ? t(words.deleting) : run && checkingText && t(checkingText)}</div>
      {asked && <Question title={t.rich(words.ask, {name: quote(nameOf(asked.item))})} confirm={t(words.confirm)} opener={asked.opener} onConfirm={() => void confirmed(asked.item)} onCancel={() => setAsked(null)}>{body(asked.item, asked.told)}</Question>}
    </>,
  };
}

/** Gives the focus back once the list has loaded, unless the member has moved on. `load` is a new value at each load. */
export function useFocusAfter<Item>({kind, owed}: AskedDelete<Item>, load: {status: string}, heading: RefObject<HTMLElement | null>): void {
  useEffect(() => {
    if (load.status === 'loading' || !owed.current) return;
    const {key} = owed.current;
    owed.current = null;
    if (!focusLost()) return;
    const target = (key !== null && buttonOf(kind, key)) || heading.current;
    target?.focus();
    // The focus scrolled there, which a question still on its way out would undo.
    afterQuestion(() => { if (target && target === document.activeElement) target.scrollIntoView({block: 'nearest'}); });
  }, [load, kind, owed, heading]);
}

/** What came of a deletion, a new value each time. `deleted` is what is gone for sure. */
type Outcome<Item> = {message: string; deleted: Item | null};

export type SectionDelete<Item> = AskedDelete<Item> & {
  outcome: Outcome<Item> | null;
  /** Counts up each time the list is to be loaded again. */
  revision: number;
  /** Whether the outcome is still to be brought on screen. */
  unseen: RefObject<boolean>;
  /** Takes the outcome away: something newer is said. */
  clear: () => void;
};

/**
 * A deletion in a section of its own on a long page. Kept by the page and not
 * by the section, which goes and comes back when the page loads again; the
 * section shows it with {@link useSectionOutcome}.
 */
export function useSectionDelete<Item>({onReload, ...options}: Omit<Parameters<typeof useAskedDelete<Item>>[0], 'items' | 'onDone'> & {onReload?: () => void}): SectionDelete<Item> {
  const [outcome, setOutcome] = useState<Outcome<Item> | null>(null);
  const [revision, setRevision] = useState(0);
  const unseen = useRef(false);
  const deletion = useAskedDelete<Item>({
    ...options,
    onDone: (message, reload, deleted) => {
      // Whatever was said meanwhile makes way for this.
      options.onStart();
      unseen.current = true;
      setOutcome({message, deleted});
      if (!reload) return;
      setRevision(value => value + 1);
      onReload?.();
    },
  });
  return {
    ...deletion, outcome, revision, unseen,
    clear: () => setOutcome(null),
    // Announced from the page, where it is already when the words come.
    view: <><div className="sr-only" aria-live="polite">{outcome?.message}</div>{deletion.view}</>,
  };
}

/**
 * Shows, beside the list and not at the top of a long page, what came of a
 * deletion, and brings it on screen once. `onDeleted` hears what is gone.
 */
export function useSectionOutcome<Item>(deletion: SectionDelete<Item>, load: {status: string}, onDeleted: (item: Item) => void): {heading: RefObject<HTMLHeadingElement | null>; notice: ReactNode} {
  const {outcome, unseen} = deletion;
  const heading = useRef<HTMLHeadingElement>(null);
  const notice = useRef<HTMLDivElement>(null);
  const hear = useRef(onDeleted);
  useEffect(() => { hear.current = onDeleted; });
  useFocusAfter(deletion, load, heading);
  useEffect(() => {
    if (outcome?.deleted) hear.current(outcome.deleted);
    if (!outcome || !unseen.current) return;
    // One the page draws anew before that is brought on screen then.
    return afterQuestion(() => {
      if (!notice.current) return;
      unseen.current = false;
      notice.current.scrollIntoView({block: 'nearest'});
    });
  }, [outcome, unseen]);
  return {heading, notice: outcome && <div ref={notice} className="object-page__notice"><Alert variant="info" title={outcome.message} /></div>};
}

/** What a list's form is left on once `gone` may be: a form of that one is closed, any other kept. */
export function keepOther<Item extends {name: string}>(gone: Item): (editing: Item | 'new' | null) => Item | 'new' | null {
  return editing => editing !== null && editing !== 'new' && editing.name === gone.name ? null : editing;
}

/** The Delete of one item, and what is under way with it. `itemKey` is the deletion's own key of it. */
export function DeleteButton<Item>({deletion: {kind, run, ask}, item, itemKey, name}: {deletion: AskedDelete<Item>; item: Item; itemKey: string; name: string}) {
  const t = useT();
  const mine = run?.key === itemKey;
  return <>
    <Button size="small" variant="quiet" className="object-delete" data-delete-kind={kind} data-delete={itemKey} aria-haspopup="dialog" aria-disabled={run?.step === 'deleting' || mine || undefined} aria-busy={mine || undefined} onClick={event => ask(item, event.currentTarget)} aria-label={t.accessibleName('objects.manager.delete_field.button', {name})}>{t('common.delete')}</Button>
    {mine && <span className="object-delete__run" aria-hidden="true">{t(run.step === 'checking' ? 'objects.manager.delete_field.checking' : 'objects.manager.delete_field.deleting_short')}</span>}
  </>;
}
